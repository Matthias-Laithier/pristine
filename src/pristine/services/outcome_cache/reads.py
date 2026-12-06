from pristine.engine.read_digests import ABSENT
from pristine.reports.findings import Finding, FindingKind, Severity
from pristine.reports.outcome_lines import MalformedOutcomeLine, decoded_read, decoded_signature, decoded_suppressed
from pristine.reports.outcomes import Checked, FileRead, Signature
from pristine.services.outcome_cache.inputs import FileInputs

type Observation = tuple[str, FileRead]
_READ_FIELDS = 4
_SEVERITIES = {severity.value: severity for severity in Severity}
_KINDS = {kind.value: kind for kind in FindingKind}
_CODE_FIELDS = 4
_EXTENDED_FIELDS = 5


def _encode_finding(finding: Finding) -> tuple[object, ...]:
    fields = (finding.line, finding.check_id, finding.severity, finding.message)
    return fields if finding.kind is FindingKind.CODE else (*fields, finding.kind)


def compact_record(outcome: Checked) -> dict[str, object]:
    entry: dict[str, object] = {"kind": "checked", "cf": [_encode_finding(finding) for finding in outcome.findings]}
    if outcome.suppressed:
        entry["suppressed"] = outcome.suppressed
    return entry


def _decode_findings(path: str, records: object) -> list[Finding]:
    if type(records) is not list:
        raise MalformedOutcomeLine("the compact findings are not an array")
    findings: list[Finding] = []
    code, severities, kinds, make = FindingKind.CODE, _SEVERITIES, _KINDS, Finding
    append = findings.append
    for fields in records:
        if type(fields) is not list or (size := len(fields)) not in (_CODE_FIELDS, _EXTENDED_FIELDS):
            raise MalformedOutcomeLine("a compact finding does not have four or five fields")
        line, check_id, severity, message = fields[0], fields[1], fields[2], fields[3]
        if type(line) is not int or type(check_id) is not str or type(severity) is not str or type(message) is not str:
            raise MalformedOutcomeLine("a compact finding lacks a line, check ID, severity, or message")
        if size == _CODE_FIELDS:
            append(make(path, line, check_id, severities[severity], message, code))
            continue
        kind = fields[4]
        if type(kind) is not str:
            raise MalformedOutcomeLine("a compact finding lacks its kind")
        append(make(path, line, check_id, severities[severity], message, kinds[kind]))
    return findings


def decode_compact(path: str, entry: dict[str, object], reads: dict[str, FileRead]) -> Checked:
    return Checked(
        _decode_findings(path, entry.get("cf")),
        reads,
        decoded_suppressed(entry.get("suppressed")),
    )


def _decoded_observation(row: object) -> Observation:
    if type(row) is not list or len(row) != _READ_FIELDS:
        raise MalformedOutcomeLine("a compact read does not have four fields")
    path, listed, digest, signature = row
    if type(path) is not str or type(listed) is not bool or type(digest) is not str:
        raise MalformedOutcomeLine("a compact read lacks its path, listing flag, or digest")
    return path, FileRead(listed, digest, decoded_signature(signature))


class StoredReads:
    def __init__(self, rows: list[object], inputs: FileInputs, cutoff_ns: int) -> None:
        self.rows = rows
        self.inputs = inputs
        self.cutoff_ns = cutoff_ns
        self.verified: dict[int, Observation | None] = {}
        self.legacy: dict[str, FileRead] = {}

    def _decode(self, index: int) -> Observation | None:
        path, read = _decoded_observation(self.rows[index])
        return (path, read) if self.inputs.current(path, read, self.cutoff_ns) else None

    def compact(self, ids: object) -> dict[str, FileRead] | None:
        if type(ids) is not list:
            return None
        reads: dict[str, FileRead] = {}
        for index in ids:
            if type(index) is not int or not 0 <= index < len(self.rows):
                raise MalformedOutcomeLine("a compact read reference is not a valid index")
            if index not in self.verified:
                self.verified[index] = self._decode(index)
            observation = self.verified[index]
            if observation is None:
                return None
            path, read = observation
            if path in reads:
                raise MalformedOutcomeLine("a compact read path is repeated")
            reads[path] = read
        return reads

    def _legacy_read(self, path: str, row: object) -> FileRead | None:
        previous = self.legacy.get(path)
        read = decoded_read(row, previous)
        if read is previous:
            return read
        if not self.inputs.current(path, read, self.cutoff_ns):
            return None
        self.legacy[path] = read
        return read

    def verbose(self, rows: object, *, observed: bool) -> dict[str, FileRead] | None:
        if rows is None:
            return None
        if type(rows) is not dict:
            raise MalformedOutcomeLine("the file reads are not keyed by path")
        reads: dict[str, FileRead] = {}
        for path, row in rows.items():
            if type(path) is not str:
                raise MalformedOutcomeLine("the file reads are not keyed by path")
            fields = _legacy_observed_fields(row) if observed else row
            read = self._legacy_read(path, fields)
            if read is None:
                return None
            reads[path] = read
        return reads


def _legacy_observed_fields(row: object) -> object:
    if type(row) is not dict or "listed" in row or type(missing := row.get("missing")) is not bool:
        return row
    return {
        "listed": False,
        "digest": ABSENT if missing else row.get("digest"),
        "signature": row.get("sig"),
    }


class ReadIndex:
    def __init__(self) -> None:
        self.rows: list[tuple[str, bool, str, Signature | None]] = []
        self.ids: dict[Observation, int] = {}
        self.remapped: dict[int, int] = {}

    def _index(self, path: str, read: FileRead) -> int:
        observation = path, read
        if (index := self.ids.get(observation)) is None:
            index = self.ids[observation] = len(self.rows)
            self.rows.append((path, read.listed, read.digest, read.signature))
        return index

    def encode(self, entry: dict[str, object], reads: dict[str, FileRead]) -> dict[str, object]:
        return {**entry, "co": [self._index(path, read) for path, read in reads.items()]}

    def _relocated_id(self, index: object, rows: list[object]) -> int:
        if type(index) is not int or not 0 <= index < len(rows):
            raise MalformedOutcomeLine("a compact read reference is not a valid index")
        if (remapped := self.remapped.get(index)) is None:
            remapped = self.remapped[index] = self._index(*_decoded_observation(rows[index]))
        return remapped

    def relocate(self, entry: dict[str, object], rows: list[object]) -> dict[str, object]:
        ids = entry.get("co")
        if type(ids) is not list:
            return entry
        try:
            new_ids = [self._relocated_id(index, rows) for index in ids]
        except MalformedOutcomeLine:
            return {**entry, "co": None}
        return {**entry, "co": new_ids}
