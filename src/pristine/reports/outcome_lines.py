import json

from pristine.reports import outcomes as out
from pristine.reports.findings import Finding, FindingKind, Severity, finding_record
from pristine.reports.outcomes import Checked, FileRead, Outcome, Signature, Skipped, Unchecked, Unsupported

type ReasonOutcome = Unchecked | Unsupported | Skipped

REASON_OUTCOMES: dict[str, type[ReasonOutcome]] = {
    "unchecked": Unchecked,
    "unsupported": Unsupported,
    "skipped": Skipped,
}
OUTCOME_KINDS: dict[type[ReasonOutcome], str] = {kind: name for name, kind in REASON_OUTCOMES.items()}
_SEVERITY_BY_VALUE = {severity.value: severity for severity in Severity}
_KIND_BY_VALUE = {kind.value: kind for kind in FindingKind}
SIGNATURE_FIELDS, PAIR_FIELDS, PY_IMPORT_FIELDS = 5, 2, 4


class MalformedOutcomeLine(ValueError):
    pass


def encoded_outcome(path: str, outcome: Outcome) -> str:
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
    if outcome.clone_blocks:
        record["blocks"] = [[line, key] for line, key in outcome.clone_blocks]
    if outcome.py_imports:
        record["pi"] = [[line, level, mod, list(names)] for line, level, mod, names in outcome.py_imports]
    if outcome.script_specs:
        record["ss"] = [[spec, line] for spec, line in outcome.script_specs]
    if outcome.py_blocks:
        record["pb"] = [[line, key] for line, key in outcome.py_blocks]
    return record


def signature_from_record(value: object) -> Signature | None:
    if not isinstance(value, list) or len(value) != SIGNATURE_FIELDS:
        return None
    d, i, s, m, c = value
    ok = type(d) is int and type(i) is int and type(s) is int and type(m) is int and type(c) is int
    return (d, i, s, m, c) if ok else None


def decoded_signature(value: object) -> Signature | None:
    signature = signature_from_record(value)
    if signature is None and value is not None:
        raise MalformedOutcomeLine("a file read signature is not five integers")
    return signature


def decoded_read(entry: object, previous: FileRead | None = None) -> FileRead:
    listed, digest = (entry.get("listed"), entry.get("digest")) if isinstance(entry, dict) else (None, None)
    if not isinstance(entry, dict) or not isinstance(listed, bool) or not isinstance(digest, str):
        raise MalformedOutcomeLine("a file read lacks its listing flag or digest")
    signature = decoded_signature(entry.get("signature"))
    if (
        previous is not None
        and previous.listed is listed
        and previous.digest == digest
        and previous.signature == signature
    ):
        return previous
    return FileRead(listed, digest, signature)


def decoded_reads(reads: object) -> dict[str, FileRead] | None:
    if reads is None:
        return None
    if not isinstance(reads, dict) or not all(isinstance(path, str) for path in reads):
        raise MalformedOutcomeLine("the file reads are not keyed by path")
    return {path: decoded_read(entry) for path, entry in reads.items()}


def decoded_finding(entry: object) -> Finding:
    if not isinstance(entry, dict):
        raise MalformedOutcomeLine("a finding is not an object")
    path, check_id, message = entry.get("path"), entry.get("check_id"), entry.get("message")
    line, severity_value = entry.get("line"), entry.get("severity")
    kind_value = entry.get("kind", "code")
    severity = _SEVERITY_BY_VALUE.get(severity_value) if isinstance(severity_value, str) else None
    kind = _KIND_BY_VALUE.get(kind_value) if isinstance(kind_value, str) else None
    has_texts = isinstance(path, str) and isinstance(check_id, str) and isinstance(message, str)
    if not has_texts or type(line) is not int or severity is None or kind is None:
        raise MalformedOutcomeLine("a finding lacks a path, line, check ID, severity, message, or kind")
    return Finding.from_fields(path, line, check_id, severity, message, kind)


def decoded_suppressed(value: object) -> int:
    if value is None:
        return 0
    if type(value) is not int or value < 0:
        raise MalformedOutcomeLine("suppressed count must be a non-negative integer")
    return value


def decoded_body(document: dict[str, object]) -> Outcome:
    kind, reason, findings = document.get("kind"), document.get("reason"), document.get("findings")
    if kind == "checked" and isinstance(findings, list):
        return decoded_checked(
            findings,
            decoded_reads(document.get("reads")),
            document.get("suppressed"),
            decoded_clone_blocks(document["blocks"]) if "blocks" in document else (),
            decoded_py_imports(document["pi"]) if "pi" in document else (),
            decoded_script_specs(document["ss"]) if "ss" in document else (),
            decoded_clone_blocks(document["pb"]) if "pb" in document else (),
        )
    if isinstance(kind, str) and isinstance(reason, str) and (outcome := REASON_OUTCOMES.get(kind)) is not None:
        return outcome(reason)
    raise MalformedOutcomeLine("the outcome has no known kind with its fields")


def _decode_pairs[A, B](
    value: object, first_type: type[A], second_type: type[B], label: str
) -> tuple[tuple[A, B], ...]:
    if not isinstance(value, list):
        raise MalformedOutcomeLine(f"the {label} are not an array")
    pairs: list[tuple[A, B]] = []
    for item in value:
        if not isinstance(item, list) or len(item) != PAIR_FIELDS:
            raise MalformedOutcomeLine(f"a {label} entry does not have two fields")
        first, second = item
        if type(first) is not first_type or type(second) is not second_type:
            raise MalformedOutcomeLine(f"a {label} entry has invalid field types")
        pairs.append((first, second))
    return tuple(pairs)


def decoded_clone_blocks(value: object) -> tuple[out.CloneBlockRecord, ...]:
    return _decode_pairs(value, int, str, "clone blocks")


def decoded_script_specs(value: object) -> tuple[out.ScriptSpecifierRecord, ...]:
    return _decode_pairs(value, str, int, "script specifiers")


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


def decoded_checked(
    findings: list[object],
    reads: dict[str, FileRead] | None,
    suppressed: object,
    blocks: tuple[out.CloneBlockRecord, ...] = (),
    py_imports: tuple[out.PythonImportRecord, ...] = (),
    script_specs: tuple[out.ScriptSpecifierRecord, ...] = (),
    py_blocks: tuple[out.CloneBlockRecord, ...] = (),
) -> Checked:
    items = [decoded_finding(entry) for entry in findings]
    return Checked(items, reads, decoded_suppressed(suppressed), blocks, py_imports, script_specs, py_blocks)


def decoded_outcome(line: str) -> tuple[str, Outcome]:
    try:
        document = json.loads(line)
    except json.JSONDecodeError as error:
        raise MalformedOutcomeLine("the line is not JSON") from error
    path = document.get("path") if isinstance(document, dict) else None
    if not isinstance(path, str):
        raise MalformedOutcomeLine("the line is not an object with a path")
    return path, decoded_body(document)
