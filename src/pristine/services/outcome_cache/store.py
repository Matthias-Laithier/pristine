import hashlib
import hmac
import json
from collections.abc import Iterator
from contextlib import suppress
from pathlib import Path
from typing import TypeGuard

from pristine.reports.outcome_lines import decoded_body, outcome_record
from pristine.reports.outcomes import Checked, Outcome, Skipped, Unsupported
from pristine.services.outcome_cache.compact import compact_record, decode_compact
from pristine.services.outcome_cache.files import read_limited_with_mtime, write_atomically
from pristine.services.outcome_cache.inputs import FileInputs

CACHEABLE = (Checked, Skipped, Unsupported)
SEAL_SEPARATOR = b"\n"
ENTRY_LIMIT = 200_000
RACY_WINDOW_NS = 2_000_000_000

type Entries = dict[str, dict[str, object]]


def _is_json_object(value: object) -> TypeGuard[dict[str, object]]:
    return isinstance(value, dict)


def valid_outcome(entry: object, path: str, key: str) -> Outcome | None:
    if not isinstance(entry, dict) or entry.get("key") != key:
        return None
    try:
        if entry.get("kind") == "checked" and "cf" in entry:
            return decode_compact(path, entry)
        outcome = decoded_body(entry)
    except KeyError, ValueError:
        return None
    if not isinstance(outcome, CACHEABLE):
        return None
    if isinstance(outcome, Checked) and any(finding.path != path for finding in outcome.findings):
        return None
    return outcome


class OutcomeCache:
    def __init__(self, location: Path, inputs: FileInputs, secret: bytes) -> None:
        self.location = location
        self.inputs = inputs
        self.secret = secret
        self.stored: dict[str, object] = {}
        self.fresh: Entries = {}
        self.keys: dict[str, str] = {}
        self.dirty = False

    def seal(self, payload: bytes) -> bytes:
        return hmac.digest(self.secret, payload, hashlib.sha256).hex().encode()

    def load(self) -> tuple[dict[str, object], int]:
        data, modified_ns = read_limited_with_mtime(self.location)
        seal, separator, payload = (b"", b"", b"") if data is None else data.partition(SEAL_SEPARATOR)
        if not separator or not hmac.compare_digest(seal, self.seal(payload)):
            return {}, 0
        try:
            document: object = json.loads(payload)
        except ValueError:
            return {}, 0
        if not _is_json_object(document):
            return {}, 0
        return document, modified_ns - RACY_WINDOW_NS

    def lookup(self, paths: list[str]) -> tuple[dict[str, Outcome], list[str]]:
        self.stored, cutoff_ns = self.load()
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
            outcome = valid_outcome(entry, path, key)
            if outcome is not None and entry is not None and self.inputs.reusable(outcome, cutoff_ns):
                hits[path] = outcome
                self.inputs.observed(path, outcome, use_verified=True)
                self.fresh[path] = entry
            else:
                misses.append(path)
        return hits, misses

    def _fresh_entry(self, path: str, key: str, outcome: Outcome) -> dict[str, object]:
        if isinstance(outcome, Checked) and all(finding.path == path for finding in outcome.findings):
            entry = {"key": key, **compact_record(outcome)}
        else:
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
        if kept == self.stored:
            return
        payload = json.dumps(kept, separators=(",", ":")).encode()
        with suppress(OSError):
            write_atomically(self.location, self.seal(payload) + SEAL_SEPARATOR + payload)
