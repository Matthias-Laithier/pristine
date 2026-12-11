import json

from pristine.reports import outcomes as out
from pristine.reports.findings import Finding, FindingKind, Severity, finding_record
from pristine.reports.outcomes import (
    Checked,
    FileRead,
    MalformedOutcomeLine,
    Outcome,
    Skipped,
    Unchecked,
    Unsupported,
    decoded_cohesion,
    decoded_contract_hits,
    decoded_pairs,
    decoded_read,
    decoded_reads,
    decoded_signature,
    signature_from_record,
)

__all__ = [
    "MalformedOutcomeLine",
    "checked_metadata",
    "decoded_body",
    "decoded_checked",
    "decoded_outcome",
    "decoded_read",
    "decoded_signature",
    "decoded_suppressed",
    "encoded_outcome",
    "outcome_record",
    "signature_from_record",
]

type ReasonOutcome = Unchecked | Unsupported | Skipped

REASON_OUTCOMES: dict[str, type[ReasonOutcome]] = {
    "unchecked": Unchecked,
    "unsupported": Unsupported,
    "skipped": Skipped,
}
OUTCOME_KINDS: dict[type[ReasonOutcome], str] = {kind: name for name, kind in REASON_OUTCOMES.items()}
_SEVERITY_BY_VALUE = {severity.value: severity for severity in Severity}
_KIND_BY_VALUE = {kind.value: kind for kind in FindingKind}
PY_IMPORT_FIELDS, FINDING_FIELDS, EXTENDED_FINDING_FIELDS = 4, 4, 5


def _compact_finding(finding: Finding) -> tuple[object, ...]:
    _, line, check, severity, message, kind = finding
    short = (line, check, severity.value, message)
    return short if kind is FindingKind.CODE else (*short, kind.value)


def encoded_outcome(path: str, outcome: Outcome) -> str:
    if isinstance(outcome, Checked) and outcome.findings and all(f.path == path for f in outcome.findings):
        rows = [_compact_finding(finding) for finding in outcome.findings]
        record = {"path": path, "kind": "checked", "cf": rows, **checked_metadata(outcome)}
        return json.dumps(record, separators=(",", ":")) + "\n"
    return json.dumps({"path": path, **outcome_record(outcome)}) + "\n"


def outcome_record(outcome: Outcome) -> dict[str, object]:
    if not isinstance(outcome, Checked):
        return {"kind": OUTCOME_KINDS[type(outcome)], "reason": outcome.reason}
    return {
        "kind": "checked",
        "findings": [finding_record(item) for item in outcome.findings],
        **checked_metadata(outcome),
    }


def checked_metadata(outcome: Checked) -> dict[str, object]:
    record: dict[str, object] = {}
    if outcome.reads is not None:
        record["reads"] = {
            path: {"listed": read.listed, "digest": read.digest, "signature": read.signature}
            for path, read in outcome.reads.items()
        }
    if outcome.suppressed:
        record["suppressed"] = outcome.suppressed
    for key, rows in (
        ("blocks", outcome.clone_blocks),
        ("pi", outcome.py_imports),
        ("ss", outcome.script_specs),
        ("pb", outcome.py_blocks),
        ("sb", outcome.structural_blocks),
    ):
        if rows:
            record[key] = rows
    for key, facts in (
        ("sf", outcome.singleton_facts),
        ("ch", outcome.cohesion_facts),
        ("cs", outcome.contract_hits),
        ("sig", outcome.source_signature),
    ):
        if facts is not None:
            record[key] = "" if key == "ch" and facts == ("", "") else facts
    return record


def decoded_finding(entry: object) -> Finding:
    if not isinstance(entry, dict):
        raise MalformedOutcomeLine("a finding is not an object")
    return _finding(
        entry.get("path"),
        entry.get("line"),
        entry.get("check_id"),
        entry.get("severity"),
        entry.get("message"),
        entry.get("kind", "code"),
    )


def _finding(
    path: object, line: object, check_id: object, severity_value: object, message: object, kind_value: object
) -> Finding:
    severity = _SEVERITY_BY_VALUE.get(severity_value) if isinstance(severity_value, str) else None
    kind = _KIND_BY_VALUE.get(kind_value) if isinstance(kind_value, str) else None
    has_texts = isinstance(path, str) and isinstance(check_id, str) and isinstance(message, str)
    if not has_texts or type(line) is not int or severity is None or kind is None:
        raise MalformedOutcomeLine("a finding lacks a path, line, check ID, severity, message, or kind")
    return Finding.from_fields(path, line, check_id, severity, message, kind)


def _decoded_findings(document: dict[str, object], path: str | None) -> list[Finding]:
    if isinstance(items := document.get("findings"), list):
        return [decoded_finding(item) for item in items]
    if path is None or not isinstance(rows := document.get("cf"), list):
        raise MalformedOutcomeLine("the checked outcome has no findings array")
    findings: list[Finding] = []
    for row in rows:
        if not isinstance(row, list) or len(row) not in (FINDING_FIELDS, EXTENDED_FINDING_FIELDS):
            raise MalformedOutcomeLine("a compact finding does not have four or five fields")
        kind = "code" if len(row) == FINDING_FIELDS else row[4]
        findings.append(_finding(path, row[0], row[1], row[2], row[3], kind))
    return findings


def decoded_suppressed(value: object) -> int:
    if value is None:
        return 0
    if type(value) is not int or value < 0:
        raise MalformedOutcomeLine("suppressed count must be a non-negative integer")
    return value


def decoded_body(document: dict[str, object], *, path: str | None = None) -> Outcome:
    kind, reason = document.get("kind"), document.get("reason")
    if kind == "checked":
        return Checked(
            _decoded_findings(document, path),
            decoded_reads(document.get("reads")),
            decoded_suppressed(document.get("suppressed")),
            decoded_pairs(document.get("blocks", []), int, str),
            decoded_py_imports(document.get("pi", [])),
            decoded_pairs(document.get("ss", []), str, int),
            decoded_pairs(document.get("pb", []), int, str),
            decoded_pairs(document.get("sb", []), int, str),
            decoded_pairs(document["sf"], str, int) if "sf" in document else None,
            decoded_cohesion(document["ch"]) if "ch" in document else None,
            decoded_contract_hits(document["cs"]) if "cs" in document else None,
            decoded_signature(document.get("sig")),
        )
    if isinstance(kind, str) and isinstance(reason, str) and (outcome := REASON_OUTCOMES.get(kind)) is not None:
        return outcome(reason)
    raise MalformedOutcomeLine("the outcome has no known kind with its fields")


def _decoded_py_import(item: object) -> out.PythonImportRecord:
    if not isinstance(item, list) or len(item) != PY_IMPORT_FIELDS:
        raise MalformedOutcomeLine("a python import does not have four fields")
    line, level, mod, raw_names = item
    if type(line) is not int or type(level) is not int or not isinstance(mod, str) or not isinstance(raw_names, list):
        raise MalformedOutcomeLine("a python import has invalid fields")
    names = [name for name in raw_names if isinstance(name, str)]
    if len(names) != len(raw_names):
        raise MalformedOutcomeLine("a python import has non-string names")
    return line, level, mod, tuple(names)


def decoded_py_imports(value: object) -> tuple[out.PythonImportRecord, ...]:
    if not isinstance(value, list):
        raise MalformedOutcomeLine("the python imports are not an array")
    return tuple(_decoded_py_import(item) for item in value)


def decoded_checked(findings: list[object], reads: dict[str, FileRead] | None, suppressed: object) -> Checked:
    return Checked([decoded_finding(entry) for entry in findings], reads, decoded_suppressed(suppressed))


def decoded_outcome(line: str) -> tuple[str, Outcome]:
    try:
        document = json.loads(line)
    except json.JSONDecodeError as error:
        raise MalformedOutcomeLine("the line is not JSON") from error
    path = document.get("path") if isinstance(document, dict) else None
    if not isinstance(path, str):
        raise MalformedOutcomeLine("the line is not an object with a path")
    return path, decoded_body(document, path=path)
