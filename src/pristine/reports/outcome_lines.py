import json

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
SIGNATURE_FIELDS = 5
CLONE_BLOCK_FIELDS = 2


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
    return record


def signature_from_record(value: object) -> Signature | None:
    if not isinstance(value, list) or len(value) != SIGNATURE_FIELDS:
        return None
    device, inode, size, modified, changed = value
    if (
        type(device) is int
        and type(inode) is int
        and type(size) is int
        and type(modified) is int
        and type(changed) is int
    ):
        return device, inode, size, modified, changed
    return None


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
        blocks = decoded_clone_blocks(document["blocks"]) if "blocks" in document else ()
        return decoded_checked(findings, decoded_reads(document.get("reads")), document.get("suppressed"), blocks)
    if isinstance(kind, str) and isinstance(reason, str) and (outcome := REASON_OUTCOMES.get(kind)) is not None:
        return outcome(reason)
    raise MalformedOutcomeLine("the outcome has no known kind with its fields")


def decoded_clone_blocks(value: object) -> tuple[tuple[int, str], ...]:
    if not isinstance(value, list):
        raise MalformedOutcomeLine("the clone blocks are not an array")
    blocks: list[tuple[int, str]] = []
    for block in value:
        if not isinstance(block, list) or len(block) != CLONE_BLOCK_FIELDS:
            raise MalformedOutcomeLine("a clone block does not have two fields")
        line, key = block
        if type(line) is not int or not isinstance(key, str):
            raise MalformedOutcomeLine("a clone block lacks a line or key")
        blocks.append((line, key))
    return tuple(blocks)


def decoded_checked(
    findings: list[object],
    reads: dict[str, FileRead] | None,
    suppressed: object,
    blocks: tuple[tuple[int, str], ...] = (),
) -> Checked:
    return Checked([decoded_finding(entry) for entry in findings], reads, decoded_suppressed(suppressed), blocks)


def decoded_outcome(line: str) -> tuple[str, Outcome]:
    try:
        document = json.loads(line)
    except json.JSONDecodeError as error:
        raise MalformedOutcomeLine("the line is not JSON") from error
    path = document.get("path") if isinstance(document, dict) else None
    if not isinstance(path, str):
        raise MalformedOutcomeLine("the line is not an object with a path")
    return path, decoded_body(document)
