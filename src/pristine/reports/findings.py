from collections.abc import Callable, Iterable, Mapping, Sequence
from dataclasses import dataclass
from enum import StrEnum
from typing import NamedTuple
lazy from json.encoder import encode_basestring_ascii


class Severity(StrEnum):
    ERROR = "error"
    WARNING = "warning"


class FindingKind(StrEnum):
    CODE = "code"
    VERIFICATION = "verification"


class Finding(NamedTuple):
    path: str
    line: int
    check_id: str
    severity: Severity
    message: str
    kind: FindingKind = FindingKind.CODE

    @staticmethod
    def from_fields(
        path: str, line: int, check_id: str, severity: Severity, message: str, kind: FindingKind
    ) -> Finding:
        return Finding.__new__(Finding, path, line, check_id, severity, message, kind)


def finding_record(finding: Finding) -> dict[str, object]:
    path, line, check_id, severity, message, kind = finding
    if kind is FindingKind.CODE:
        return {
            "path": path,
            "line": line,
            "check_id": check_id,
            "severity": severity,
            "message": message,
        }
    return {
        "path": path,
        "line": line,
        "check_id": check_id,
        "severity": severity,
        "message": message,
        "kind": kind,
    }


def _finding_mid(cid: str, sev: Severity, cid_cache: dict[str, str], mid_cache: dict[tuple[str, Severity], str]) -> str:
    ec = cid_cache.get(cid) or cid_cache.setdefault(cid, encode_basestring_ascii(cid))
    return mid_cache.setdefault(
        (cid, sev), f',\n      "check_id": {ec},\n      "severity": "{sev.value}",\n      "message": '
    )


def _finding_end(finding: Finding, snippet_for: Callable[[Finding], str | None] | None) -> str:
    tail = "" if finding[5] is FindingKind.CODE else f',\n      "kind": "{finding[5].value}"'
    if snippet_for is not None and (snippet := snippet_for(finding)) is not None:
        tail += f',\n      "snippet": {encode_basestring_ascii(snippet)}'
    return tail + "\n    }"


def _write_findings_json(
    write: Callable[[str], int],
    groups: Iterable[tuple[str, Sequence[Finding]]],
    stop: int,
    *,
    snippet_for: Callable[[Finding], str | None] | None,
    paths: dict[str, str],
    cids: dict[str, str],
) -> None:
    if stop <= 0:
        write("[]")
        return
    enc, code, mids = encode_basestring_ascii, FindingKind.CODE, dict[tuple[str, Severity], str]()
    remaining, first = stop, True
    for path, items in groups:
        if remaining <= 0:
            break
        head = '    {\n      "path": ' + paths.setdefault(path, enc(path)) + ',\n      "line": '
        next_head = ",\n" + head
        chunk = items if len(items) <= remaining else items[:remaining]
        remaining -= len(chunk)
        for finding in chunk:
            _, line, cid, sev, msg, kind = finding
            mid = mids.get((cid, sev)) or _finding_mid(cid, sev, cids, mids)
            end = "\n    }" if kind is code and snippet_for is None else _finding_end(finding, snippet_for)
            write(f"{'[\n' + head if first else next_head}{line}{mid}{enc(msg)}{end}")
            first = False
    write("[]" if first else "\n  ]")


def _counts_json(counts: Mapping[str, int], cids: dict[str, str]) -> str:
    enc = encode_basestring_ascii
    items = counts.items() if len(counts) == 1 else sorted(counts.items())
    rows = [f"        {cids.get(cid) or cids.setdefault(cid, enc(cid))}: {n}" for cid, n in items]
    return "{\n" + ",\n".join(rows) + "\n      }"


def _write_triage_json(
    write: Callable[[str], int],
    rows: Sequence[tuple[str, int, int, Mapping[str, int], Mapping[str, int]]],
    paths: dict[str, str],
    cids: dict[str, str],
) -> None:
    if not rows:
        write("[]")
        return
    enc = encode_basestring_ascii
    write("[\n")
    for index, (path, distinct, total, fix_counts, verify_counts) in enumerate(rows):
        ep = paths.get(path) or enc(path)
        fix = _counts_json(fix_counts, cids) if fix_counts else "{}"
        ver = _counts_json(verify_counts, cids) if verify_counts else "{}"
        sep = ",\n" if index else ""
        write(
            f'{sep}    {{\n      "path": {ep},\n      "distinct_checks": {distinct},\n'
            f'      "findings": {total},\n      "fix": {fix},\n      "verify": {ver}\n    }}'
        )
    write("\n  ]")


def write_findings_and_triage_json(
    write: Callable[[str], int],
    groups: Iterable[tuple[str, Sequence[Finding]]],
    rows: Sequence[tuple[str, int, int, Mapping[str, int], Mapping[str, int]]],
    stop: int,
    *,
    snippet_for: Callable[[Finding], str | None] | None,
) -> None:
    paths: dict[str, str] = {}
    cids: dict[str, str] = {}
    _write_findings_json(write, groups, stop, snippet_for=snippet_for, paths=paths, cids=cids)
    write(',\n  "triage": ')
    _write_triage_json(write, rows, paths, cids)


@dataclass(frozen=True, slots=True)
class Limit:
    target: int
    hard: int

    def severity_for(self, measured: int) -> Severity | None:
        if measured > self.hard:
            return Severity.ERROR
        if measured > self.target:
            return Severity.WARNING
        return None

    def describe(self) -> str:
        return f"target {self.target}, hard limit {self.hard}"
