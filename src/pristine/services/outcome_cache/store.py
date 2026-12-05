import hashlib
import hmac
import json
from collections.abc import Iterator
from contextlib import suppress
from pathlib import Path
from typing import TypeGuard

from pristine.reports.outcome_lines import decoded_body, decoded_checked, outcome_record
from pristine.reports.outcomes import Checked, FileRead, Outcome, Skipped, Unsupported
from pristine.services.outcome_cache.compact import compact_record, decode_compact
from pristine.services.outcome_cache.files import read_limited_with_mtime, write_atomically
from pristine.services.outcome_cache.inputs import FileInputs
from pristine.services.outcome_cache.reads import ReadIndex, StoredReads

CACHEABLE = (Checked, Skipped, Unsupported)
SEAL_SEPARATOR = b"\n"
ENTRY_LIMIT = 200_000
RACY_WINDOW_NS = 2_000_000_000
STORE_FORMAT = "indexed-reads-1"
STORE_FIELDS = 3

type Entries = dict[str, dict[str, object]]


def _is_json_object(value: object) -> TypeGuard[dict[str, object]]:
    return isinstance(value, dict)


def _is_json_array(value: object) -> TypeGuard[list[object]]:
    return isinstance(value, list)


def _valid_outcome(entry: dict[str, object], path: str, key: str, stored_reads: StoredReads) -> Outcome | None:
    if entry.get("key") != key:
        return None
    try:
        if entry.get("kind") != "checked":
            outcome = decoded_body(entry)
            return outcome if isinstance(outcome, CACHEABLE) else None
        reads = (
            stored_reads.compact(entry["co"])
            if "co" in entry
            else stored_reads.verbose(entry.get("reads", entry.get("observed")), observed="reads" not in entry)
        )
        if reads is None:
            return None
        if "cf" in entry:
            return decode_compact(path, entry, reads)
        findings = entry.get("findings")
        checked = decoded_checked(findings, reads, entry.get("suppressed")) if _is_json_array(findings) else None
        return checked if checked is not None and all(finding.path == path for finding in checked.findings) else None
    except KeyError, ValueError:
        return None


class OutcomeCache:
    def __init__(self, location: Path, inputs: FileInputs, secret: bytes) -> None:
        self.location = location
        self.inputs = inputs
        self.secret = secret
        self.stored: dict[str, object] = {}
        self.stored_reads: list[object] = []
        self.fresh: Entries = {}
        self.written_reads: dict[str, dict[str, FileRead]] = {}
        self.keys: dict[str, str] = {}
        self.dirty = False

    def seal(self, payload: bytes) -> bytes:
        return hmac.digest(self.secret, payload, hashlib.sha256).hex().encode()

    def load(self) -> tuple[dict[str, object], list[object], int]:
        data, modified_ns = read_limited_with_mtime(self.location)
        seal, separator, payload = (b"", b"", b"") if data is None else data.partition(SEAL_SEPARATOR)
        if not separator or not hmac.compare_digest(seal, self.seal(payload)):
            return {}, [], 0
        try:
            document: object = json.loads(payload)
        except ValueError:
            return {}, [], 0
        cutoff_ns = modified_ns - RACY_WINDOW_NS
        if _is_json_object(document):
            return document, [], cutoff_ns
        if _is_json_array(document) and len(document) == STORE_FIELDS:
            version, entries, rows = document
            if version == STORE_FORMAT and _is_json_object(entries) and _is_json_array(rows):
                return entries, rows, cutoff_ns
        return {}, [], 0

    def lookup(self, paths: list[str]) -> tuple[dict[str, Outcome], list[str]]:
        self.inputs.reset()
        self.fresh.clear()
        self.written_reads.clear()
        self.keys.clear()
        self.dirty = False
        self.stored, self.stored_reads, cutoff_ns = self.load()
        stored_reads = StoredReads(self.stored_reads, self.inputs, cutoff_ns)
        hits: dict[str, Outcome] = {}
        misses = []
        for path in paths:
            stored_entry = self.stored.get(path)
            entry = stored_entry if isinstance(stored_entry, dict) else None
            key = self.inputs.lookup_key(path, entry, cutoff_ns)
            if key is None:
                misses.append(path)
                continue
            self.keys[path] = key
            outcome = None if entry is None else _valid_outcome(entry, path, key, stored_reads)
            if outcome is not None and entry is not None:
                hits[path] = outcome
                self.inputs.observed(path, outcome, use_verified=True)
                self.fresh[path] = entry
            else:
                misses.append(path)
        return hits, misses

    def _fresh_entry(self, path: str, key: str, outcome: Outcome) -> dict[str, object]:
        if (
            isinstance(outcome, Checked)
            and outcome.reads is not None
            and all(finding.path == path for finding in outcome.findings)
        ):
            self.written_reads[path] = outcome.reads.copy()
            entry = {"key": key, **compact_record(outcome)}
        else:
            self.written_reads.pop(path, None)
            entry = {"key": key, **outcome_record(outcome)}
        sig, resolved = self.inputs.source_metadata(path)
        if sig is not None:
            entry["sig"] = list(sig)
            entry["res"] = resolved
        return entry

    def recorded(self, outcomes: Iterator[tuple[str, Outcome]]) -> Iterator[tuple[str, Outcome]]:
        for path, outcome in outcomes:
            key = self.keys.get(path)
            if key is not None and isinstance(outcome, CACHEABLE) and self.inputs.observed(path, outcome):
                self.fresh[path] = self._fresh_entry(path, key, outcome)
                self.dirty = True
            yield path, outcome
        self.save()

    def save(self) -> None:
        if not self.dirty and self.fresh.keys() == self.stored.keys():
            return
        changed = self.inputs.changed_paths(self.fresh)
        kept = {path: entry for path, entry in self.fresh.items() if path not in changed}
        others = (
            (path, entry)
            for path, entry in self.stored.items()
            if isinstance(entry, dict) and path not in self.keys and self.inputs.exists(path)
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
        payload = json.dumps([STORE_FORMAT, entries, index.rows], separators=(",", ":")).encode()
        with suppress(OSError):
            write_atomically(self.location, self.seal(payload) + SEAL_SEPARATOR + payload)
