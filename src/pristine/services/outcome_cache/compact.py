from pristine.reports.findings import Finding, FindingKind, Severity
from pristine.reports.outcome_lines import MalformedOutcomeLine, checked_metadata, decoded_reads, decoded_suppressed
from pristine.reports.outcomes import Checked

_SEVERITIES = {severity.value: severity for severity in Severity}
_KINDS = {kind.value: kind for kind in FindingKind}
_CODE_FIELDS = 4
_EXTENDED_FIELDS = 5


def _encode_finding(finding: Finding) -> tuple[object, ...]:
    fields = (finding.line, finding.check_id, finding.severity, finding.message)
    return fields if finding.kind is FindingKind.CODE else (*fields, finding.kind)


def compact_record(outcome: Checked) -> dict[str, object]:
    return {
        "kind": "checked",
        "cf": [_encode_finding(finding) for finding in outcome.findings],
        **checked_metadata(outcome),
    }


def _decode_finding(path: str, fields: object) -> Finding:
    if not isinstance(fields, list) or len(fields) not in (_CODE_FIELDS, _EXTENDED_FIELDS):
        raise MalformedOutcomeLine("a compact finding does not have four or five fields")
    line, check_id, severity, message = fields[0], fields[1], fields[2], fields[3]
    kind = "code" if len(fields) == _CODE_FIELDS else fields[4]
    if not (
        type(line) is int
        and isinstance(check_id, str)
        and isinstance(severity, str)
        and isinstance(message, str)
        and isinstance(kind, str)
    ):
        raise MalformedOutcomeLine("a compact finding lacks a line, check ID, severity, message, or kind")
    return Finding(path, line, check_id, _SEVERITIES[severity], message, _KINDS[kind])


def decode_compact(path: str, entry: dict[str, object]) -> Checked:
    findings = entry.get("cf")
    if not isinstance(findings, list):
        raise MalformedOutcomeLine("the compact findings are not an array")
    return Checked(
        [_decode_finding(path, fields) for fields in findings],
        decoded_reads(entry.get("reads")),
        decoded_suppressed(entry.get("suppressed")),
    )
