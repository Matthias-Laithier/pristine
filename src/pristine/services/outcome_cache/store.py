from collections.abc import Iterator
from contextlib import suppress
from pathlib import Path

from pristine.reports.findings import Finding
from pristine.reports.outcome_lines import outcome_record
from pristine.reports.outcomes import Checked, FileRead, Outcome
from pristine.services.outcome_cache.files import write_atomically
from pristine.services.outcome_cache.inputs import FileInputs
from pristine.services.outcome_cache.preload import outcome_decode as decode
from pristine.services.outcome_cache.preload.compact import signature_tuple
from pristine.services.outcome_cache.preload.seal import (
    SEAL_SEPARATOR,
    STORE_FORMAT,
    encode_document,
    is_dict,
    load_outcome_store,
    seal_payload,
)
from pristine.services.outcome_cache.preload.worker import consume_preloaded_outcome
from pristine.services.outcome_cache.reads import ReadIndex, StoredReads, compact_record, verbose_record

ENTRY_LIMIT = 200_000
RACY_WINDOW_NS = 2_000_000_000

type Entries = dict[str, dict[str, object]]


class OutcomeCache:
    def __init__(self, location: Path, inputs: FileInputs, secret: bytes) -> None:
        self.location, self.inputs, self.secret = location, inputs, secret
        self.stored, self.stored_reads = dict[str, object](), list[object]()
        self.fresh: Entries = {}
        self.written_reads: dict[str, dict[str, FileRead]] = {}
        self.keys: dict[str, str] = {}
        self.dirty, self._reused, self._hit_count = False, list[str](), 0

    def seal(self, payload: bytes | memoryview) -> bytes:
        return seal_payload(self.secret, payload)

    def load(self) -> tuple[dict[str, object], list[object], int]:
        return load_outcome_store(self.location, self.secret, RACY_WINDOW_NS)

    def _record_hit(self, path: str, outcome: Outcome, hits: dict[str, Outcome]) -> None:
        hits[path] = outcome
        if isinstance(outcome, Checked) and outcome.reads is not None and len(outcome.reads) > 0:
            self.inputs.observed(path, outcome, use_verified=True)
        self._reused.append(path)

    def _lookup_slow(
        self,
        path: str,
        entry: dict[str, object] | None,
        cutoff_ns: int,
        stored_reads: StoredReads,
        hits: dict[str, Outcome],
        misses: list[str],
    ) -> None:
        key = self.inputs.lookup_key(path, entry, cutoff_ns)
        if key is None:
            misses.append(path)
            return
        self.keys[path] = key
        outcome = None if entry is None else decode.valid_outcome(entry, path, key, stored_reads)
        if outcome is not None and entry is not None:
            self._record_hit(path, outcome, hits)
        else:
            misses.append(path)

    def _lookup_entry(
        self,
        path: str,
        cutoff_ns: int,
        stored_reads: StoredReads,
        pre_cf: dict[str, list[Finding]],
        hits: dict[str, Outcome],
        misses: list[str],
    ) -> None:
        entry = self.stored.get(path)
        if not is_dict(entry) or cutoff_ns <= 0:
            self._lookup_slow(path, entry if is_dict(entry) else None, cutoff_ns, stored_reads, hits, misses)
            return
        location = path if path.startswith("/") else self.inputs.prefix + path
        metadata, resolver = self.inputs.discovered.get(location), self.inputs.resolver
        if metadata is None or not decode.fast_stat_matches(
            metadata, entry, location, cutoff_ns, resolver.directories.get, resolver
        ):
            self._lookup_slow(path, entry, cutoff_ns, stored_reads, hits, misses)
            return
        if (outcome := decode.fast_decode_outcome(entry, path, stored_reads, pre_cf)) is not None:
            self._record_hit(path, outcome, hits)
            return
        if (stored_sig := signature_tuple(entry.get("sig"))) is not None:
            self.inputs.sources[location] = stored_sig
        self.inputs.inputs_of[path] = (location,)
        if isinstance(stored_key := entry.get("key"), str):
            self.keys[path] = stored_key
        misses.append(path)

    def _load_for_lookup(
        self,
    ) -> tuple[int, dict[str, decode.PredecodedOutcome], dict[str, list[Finding]]]:
        if (preloaded := consume_preloaded_outcome(self.location, self.secret)) is not None:
            self.stored, self.stored_reads, cutoff_ns, pre_prefix, pre_outcomes, pre_cf = preloaded
            return cutoff_ns, pre_outcomes if pre_prefix == self.inputs.prefix else {}, pre_cf
        self.stored, self.stored_reads, cutoff_ns = self.load()
        return cutoff_ns, {}, {}

    def lookup(self, paths: list[str]) -> tuple[dict[str, Outcome], list[str]]:
        self.inputs.reset()
        self.fresh.clear()
        self.written_reads.clear()
        self.keys.clear()
        self._reused.clear()
        self.dirty = False
        cutoff_ns, pre_outcomes, pre_cf = self._load_for_lookup()
        stored_reads, misses = StoredReads(self.stored_reads, self.inputs, cutoff_ns), list[str]()
        if cutoff_ns > 0 and pre_outcomes:
            extra_hits: dict[str, Outcome] = {}
            fallback = lambda p: self._lookup_entry(p, cutoff_ns, stored_reads, pre_cf, extra_hits, misses)
            hits = decode.scan_predecoded(
                paths, cutoff_ns, pre_outcomes, self.inputs.discovered, self.inputs.resolver, self._reused, fallback
            )
            if extra_hits:
                hits.update(extra_hits)
        else:
            hits = {}
            for path in paths:
                self._lookup_entry(path, cutoff_ns, stored_reads, pre_cf, hits, misses)
        self._hit_count = len(hits)
        return hits, misses

    def _fresh_entry(self, path: str, key: str, outcome: Outcome) -> dict[str, object]:
        if isinstance(outcome, Checked) and outcome.reads is not None and all(f.path == path for f in outcome.findings):
            self.written_reads[path] = outcome.reads.copy()
            entry = {"key": key, **compact_record(outcome)}
        else:
            self.written_reads.pop(path, None)
            record = verbose_record(outcome) if isinstance(outcome, Checked) else outcome_record(outcome)
            entry = {"key": key, **record}
        sig, resolved = self.inputs.source_metadata(path)
        if sig is not None:
            entry["sig"], entry["res"] = sig, resolved
        return entry

    def recorded(self, outcomes: Iterator[tuple[str, Outcome]]) -> Iterator[tuple[str, Outcome]]:
        for path, outcome in outcomes:
            key = self.keys.get(path)
            if key is not None and isinstance(outcome, decode.CACHEABLE) and self.inputs.observed(path, outcome):
                self.fresh[path] = self._fresh_entry(path, key, outcome)
                self.dirty = True
            yield path, outcome
        self.save()

    def _materialize_reused(self) -> None:
        prefix, sources, inputs_of = self.inputs.prefix, self.inputs.sources, self.inputs.inputs_of
        for path in self._reused:
            if path in self.fresh or not is_dict(entry := self.stored.get(path)):
                continue
            self.fresh[path] = entry
            if path not in self.keys and isinstance(key := entry.get("key"), str):
                self.keys[path] = key
            location = path if path.startswith("/") else prefix + path
            if location not in sources:
                sources[location] = signature_tuple(entry.get("sig"))
                existing = inputs_of.get(path)
                inputs_of[path] = (location,) if existing is None else (location, *existing)

    def save(self) -> None:
        if not self.dirty and self._hit_count == len(self.stored):
            return
        self._materialize_reused()
        if not self.dirty and self.fresh.keys() == self.stored.keys():
            return
        changed = self.inputs.changed_paths(self.fresh)
        kept = {path: entry for path, entry in self.fresh.items() if path not in changed}
        others = (
            (path, entry)
            for path, entry in self.stored.items()
            if is_dict(entry) and path not in self.keys and self.inputs.exists(path)
        )
        for path, entry in others:
            if len(kept) >= ENTRY_LIMIT:
                break
            kept[path] = entry
        if not self.written_reads and kept == self.stored:
            return
        index = ReadIndex()
        entries = {
            path: index.encode(entry, reads)
            if (reads := self.written_reads.get(path)) is not None
            else index.relocate(entry, self.stored_reads)
            for path, entry in kept.items()
        }
        payload = encode_document([STORE_FORMAT, entries, index.rows])
        with suppress(OSError):
            write_atomically(self.location, self.seal(payload) + SEAL_SEPARATOR + payload)
