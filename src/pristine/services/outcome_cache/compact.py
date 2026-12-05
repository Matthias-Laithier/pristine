from pristine.reports.findings import Finding, FindingKind, Severity
from pristine.reports.outcome_lines import MalformedOutcomeLine, decoded_suppressed
from pristine.reports.outcomes import Checked, FileRead

_SEVERITIES = {severity.value: severity for severity in Severity}
_KINDS = {kind.value: kind for kind in FindingKind}
_CODE_FIELDS = 4
_EXTENDED_FIELDS = 5


def _encode_finding(finding: Finding) -> tuple[object, ...]:
    fields = (finding.line, finding.check_id, finding.severity, finding.message)
    return fields if finding.kind is FindingKind.CODE else (*fields, finding.kind)


def compact_record(outcome: Checked) -> dict[str, object]:
    entry: dict[str, object] = {
        "kind": "checked",
        "cf": [_encode_finding(finding) for finding in outcome.findings],
    }
    if outcome.suppressed:
        entry["suppressed"] = outcome.suppressed
    return entry


def _decode_findings(path: str, records: object) -> list[Finding]:
    if type(records) is not list:
        raise MalformedOutcomeLine("the compact findings are not an array")
    findings: list[Finding] = []
    code, severities, kinds, make = FindingKind.CODE, _SEVERITIES, _KINDS, Finding.from_fields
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
