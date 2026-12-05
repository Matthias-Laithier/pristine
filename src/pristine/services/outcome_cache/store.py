import hashlib
import hmac
import json
import os
from collections.abc import Iterator
from contextlib import suppress
from pathlib import Path
from typing import TypeGuard

from pristine.reports.outcome_lines import decoded_body, outcome_record
from pristine.reports.outcomes import Checked, Outcome, Skipped, Unsupported
from pristine.services.outcome_cache.files import read_limited, write_atomically
from pristine.services.outcome_cache.inputs import FileInputs

CACHEABLE = (Checked, Skipped, Unsupported)
SEAL_SEPARATOR = b"\n"
ENTRY_LIMIT = 200_000
RACY_WINDOW_NS = 2_000_000_000

type Entries = dict[str, dict[str, object]]


def _has_valid_entries(document: dict[str, object]) -> TypeGuard[Entries]:
    return all(isinstance(entry, dict) for entry in document.values())


def valid_outcome(entry: object, path: str, key: str) -> Outcome | None:
    if not isinstance(entry, dict) or entry.get("key") != key:
        return None
    try:
        outcome = decoded_body(entry)
    except ValueError:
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
        self.stored: Entries = {}
        self.fresh: Entries = {}
        self.keys: dict[str, str] = {}
        self.dirty = False

    def seal(self, payload: bytes) -> bytes:
        return hmac.digest(self.secret, payload, hashlib.sha256).hex().encode()

    def load(self) -> tuple[Entries, int]:
        try:
            cutoff_ns = os.lstat(self.location).st_mtime_ns - RACY_WINDOW_NS
        except OSError:
            cutoff_ns = 0
        data = read_limited(self.location)
        seal, separator, payload = (b"", b"", b"") if data is None else data.partition(SEAL_SEPARATOR)
        if not separator or not hmac.compare_digest(seal, self.seal(payload)):
            return {}, 0
        try:
            document = json.loads(payload)
        except ValueError:
            return {}, 0
        if not isinstance(document, dict):
            return {}, 0
        if _has_valid_entries(document):
            return document, cutoff_ns
        return {path: entry for path, entry in document.items() if isinstance(entry, dict)}, cutoff_ns

    def lookup(self, paths: list[str]) -> tuple[dict[str, Outcome], list[str]]:
        self.stored, cutoff_ns = self.load()
        hits: dict[str, Outcome] = {}
        misses = []
        for path in paths:
            stored_entry = self.stored.get(path)
            key = self.inputs.lookup_key(path, stored_entry, cutoff_ns)
            if key is None:
                misses.append(path)
                continue
            self.keys[path] = key
            outcome = valid_outcome(stored_entry, path, key)
            if outcome is None or not self.inputs.reusable(outcome, cutoff_ns):
                misses.append(path)
            else:
                hits[path] = outcome
                self.inputs.observed(path, outcome, use_verified=True)
                self.fresh[path] = self.stored[path]
        return hits, misses

    def _fresh_entry(self, path: str, key: str, outcome: Outcome) -> dict[str, object]:
        entry: dict[str, object] = {"key": key, **outcome_record(outcome)}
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
        others = (item for item in self.stored.items() if item[0] not in self.keys and self.inputs.exists(item[0]))
        for path, entry in others:
            if len(kept) >= ENTRY_LIMIT:
                break
            kept[path] = entry
        if kept == self.stored:
            return
        payload = json.dumps(kept, separators=(",", ":")).encode()
        with suppress(OSError):
            write_atomically(self.location, self.seal(payload) + SEAL_SEPARATOR + payload)
