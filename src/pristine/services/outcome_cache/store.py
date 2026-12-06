import hashlib
import hmac
from collections.abc import Iterator
from contextlib import suppress
from pathlib import Path
from typing import TypeGuard

from pristine.reports.findings import Finding, FindingKind, Severity
from pristine.reports.outcome_lines import decoded_body, decoded_checked, decoded_suppressed, outcome_record
from pristine.reports.outcomes import Checked, FileRead, Outcome, Skipped, Unsupported
from pristine.services.outcome_cache.files import (
    SEAL_SEPARATOR,
    decode_verified_document,
    encode_document,
    read_limited_with_mtime,
    sealed_payload,
    write_atomically,
)
from pristine.services.outcome_cache.inputs import FileInputs
from pristine.services.outcome_cache.reads import ReadIndex, StoredReads, compact_record, verbose_record

CACHEABLE = (Checked, Skipped, Unsupported)
ENTRY_LIMIT = 200_000
RACY_WINDOW_NS = 2_000_000_000
STORE_FORMAT = "indexed-reads-1"
STORE_FIELDS = 3
COMPACT_CODE_FIELDS = 4
COMPACT_EXTENDED_FIELDS = 5
_SEVERITIES = {severity.value: severity for severity in Severity}
_KINDS = {kind.value: kind for kind in FindingKind}

type Entries = dict[str, dict[str, object]]


def _is_json_object(value: object) -> TypeGuard[dict[str, object]]:
    return isinstance(value, dict)


def _is_json_array(value: object) -> TypeGuard[list[object]]:
    return isinstance(value, list)


def _compact_findings(path: str, records: object) -> list[Finding]:
    if type(records) is not list:
        raise ValueError("the compact findings are not an array")
    findings: list[Finding] = []
    code, severities, kinds = FindingKind.CODE, _SEVERITIES, _KINDS
    for fields in records:
        if not isinstance(fields, (tuple, list)) or (size := len(fields)) not in (
            COMPACT_CODE_FIELDS,
            COMPACT_EXTENDED_FIELDS,
        ):
            raise ValueError("a compact finding does not have four or five fields")
        line, check_id, severity, message = fields[0], fields[1], fields[2], fields[3]
        if type(line) is not int or type(check_id) is not str or type(severity) is not str or type(message) is not str:
            raise ValueError("a compact finding lacks a line, check ID, severity, or message")
        kind = code if size == COMPACT_CODE_FIELDS else kinds[fields[4]]
        findings.append(tuple.__new__(Finding, (path, line, check_id, severities[severity], message, kind)))
    return findings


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
            return Checked(_compact_findings(path, entry["cf"]), reads, decoded_suppressed(entry.get("suppressed")))
        findings = entry.get("findings")
        checked = decoded_checked(findings, reads, entry.get("suppressed")) if _is_json_array(findings) else None
        return checked if checked is not None and all(finding.path == path for finding in checked.findings) else None
    except KeyError, ValueError, TypeError:
        return None


class OutcomeCache:
    def __init__(self, location: Path, inputs: FileInputs, secret: bytes) -> None:
        self.location = location
        self.inputs = inputs
        self.secret = secret
        self.stored, self.stored_reads = dict[str, object](), list[object]()
        self.fresh: Entries = {}
        self.written_reads: dict[str, dict[str, FileRead]] = {}
        self.keys: dict[str, str] = {}
        self.dirty = False

    def seal(self, payload: bytes | memoryview) -> bytes:
        return hmac.digest(self.secret, payload, hashlib.sha256).hex().encode()

    def load(self) -> tuple[dict[str, object], list[object], int]:
        data, modified_ns = read_limited_with_mtime(self.location)
        sealed = sealed_payload(data)
        if sealed is None or not hmac.compare_digest(sealed[0], self.seal(sealed[1])):
            return {}, [], 0
        document = decode_verified_document(sealed[1])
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
            entry = {
                "key": key,
                **(verbose_record(outcome) if isinstance(outcome, Checked) else outcome_record(outcome)),
            }
        sig, resolved = self.inputs.source_metadata(path)
        if sig is not None:
            entry["sig"] = sig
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
        payload = encode_document([STORE_FORMAT, entries, index.rows])
        with suppress(OSError):
            write_atomically(self.location, self.seal(payload) + SEAL_SEPARATOR + payload)
