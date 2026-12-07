from collections.abc import Callable, Iterable, Mapping, Sequence
from dataclasses import dataclass
from enum import StrEnum
from typing import NamedTuple
lazy from json.encoder import encode_basestring_ascii

type TriageSlice = tuple[str, int, int, Mapping[str, int], Mapping[str, int], int]
type MidTables = tuple[dict[str, str], dict[str, str], dict[str, str], dict[str, str], dict[str, str]]
type SnippetFn = Callable[[Finding], str | None] | None
type WriteFn = Callable[[str], int]
type EncFn = Callable[[str], str]
type KeyCache = dict[tuple[str, ...], tuple[str, ...]]
_PAIR, LINE_LIMIT = 2, 4096
LINE_STRINGS = tuple(str(i) for i in range(LINE_LIMIT))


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
    def from_fields(path: str, line: int, check_id: str, sev: Severity, msg: str, kind: FindingKind) -> Finding:
        return Finding.__new__(Finding, path, line, check_id, sev, msg, kind)


def finding_record(finding: Finding) -> dict[str, object]:
    path, line, cid, severity, message, kind = finding
    record: dict[str, object] = {"path": path, "line": line, "check_id": cid, "severity": severity, "message": message}
    if kind is not FindingKind.CODE:
        record["kind"] = kind
    return record


def _enc_str(value: str, enc: EncFn) -> str:
    if value.isascii() and '"' not in value and "\\" not in value and value.isprintable():
        return f'"{value}"'
    return enc(value)


def _build_tables(check_ids: Iterable[str], enc: EncFn) -> MidTables:
    mids_err, mids_warn, mids_err_raw, mids_warn_raw, cid_pfx = (dict[str, str]() for _ in range(5))
    for cid in check_ids:
        ec = _enc_str(cid, enc)
        err_raw = f',\n      "check_id": {ec},\n      "severity": "error",\n      "message": '
        warn_raw = f',\n      "check_id": {ec},\n      "severity": "warning",\n      "message": '
        mids_err_raw[cid], mids_warn_raw[cid] = err_raw, warn_raw
        mids_err[cid], mids_warn[cid] = err_raw + '"', warn_raw + '"'
        cid_pfx[cid] = f"        {ec}: "
    return mids_err, mids_warn, mids_err_raw, mids_warn_raw, cid_pfx


def _finding_end(finding: Finding, snippet_for: SnippetFn, enc: EncFn) -> str:
    tail = "" if finding[5] is FindingKind.CODE else f',\n      "kind": "{finding[5].value}"'
    if snippet_for is not None and (snippet := snippet_for(finding)) is not None:
        tail += f',\n      "snippet": {_enc_str(snippet, enc)}'
    return tail + "\n    }"


def _write_code_slice(write: WriteFn, items: Sequence[Finding], head: str, tables: MidTables, enc: EncFn) -> None:
    mids_err, mids_warn, mids_err_raw, mids_warn_raw, _ = tables
    lines_tbl, error, limit = LINE_STRINGS, Severity.ERROR, LINE_LIMIT
    for _, line, cid, sev, msg, _ in items:
        ls = lines_tbl[line] if 0 <= line < limit else str(line)
        if msg.isascii() and '"' not in msg and "\\" not in msg and msg.isprintable():
            write(f'{head}{ls}{(mids_err if sev is error else mids_warn)[cid]}{msg}"\n    }}')
        else:
            write(f"{head}{ls}{(mids_err_raw if sev is error else mids_warn_raw)[cid]}{enc(msg)}\n    }}")


def _write_general(
    write: WriteFn, items: Sequence[Finding], head: str, tables: MidTables, enc: EncFn, snippet_for: SnippetFn
) -> None:
    mids_err_raw, mids_warn_raw = tables[2], tables[3]
    error, code = Severity.ERROR, FindingKind.CODE
    for finding in items:
        _, line, cid, sev, msg, kind = finding
        mid = mids_err_raw[cid] if sev is error else mids_warn_raw[cid]
        em = _enc_str(msg, enc)
        end = "\n    }" if kind is code and snippet_for is None else _finding_end(finding, snippet_for, enc)
        write(f"{head}{line}{mid}{em}{end}")


def _write_findings_json(
    write: WriteFn,
    findings: Sequence[Finding],
    slices: Sequence[TriageSlice],
    stop: int,
    snippet_for: SnippetFn,
    tables: MidTables,
    paths: dict[str, str],
    enc: EncFn,
) -> None:
    if stop <= 0 or not slices:
        write("[]")
        return
    remaining, first = stop, True
    for path, start, end, _, vc, _ in slices:
        if remaining <= 0:
            break
        ep = paths[path] = _enc_str(path, enc)
        head, take = f',\n    {{\n      "path": {ep},\n      "line": ', min(end - start, remaining)
        remaining, s0, s1 = remaining - take, start, start + take
        if first:
            _write_general(write, (findings[s0],), "[\n" + head[2:], tables, enc, snippet_for)
            first, s0 = False, s0 + 1
        if s0 >= s1:
            continue
        if vc or snippet_for is not None:
            _write_general(write, findings[s0:s1], head, tables, enc, snippet_for)
        else:
            _write_code_slice(write, findings[s0:s1], head, tables, enc)
    write("[]" if first else "\n  ]")


def _counts_json(counts: Mapping[str, int], cid_pfx: dict[str, str], key_cache: KeyCache) -> str:
    n, tbl, lim = len(counts), LINE_STRINGS, LINE_LIMIT
    if not n:
        return "{}"
    if n == 1:
        ((k, v),) = counts.items()
        return f"{{\n{cid_pfx[k]}{tbl[v] if v < lim else v}\n      }}"
    if n == _PAIR:
        (k1, v1), (k2, v2) = counts.items()
        s1, s2 = tbl[v1] if v1 < lim else v1, tbl[v2] if v2 < lim else v2
        return (
            f"{{\n{cid_pfx[k2]}{s2},\n{cid_pfx[k1]}{s1}\n      }}"
            if k1 > k2
            else f"{{\n{cid_pfx[k1]}{s1},\n{cid_pfx[k2]}{s2}\n      }}"
        )
    if (ordered := key_cache.get(tk := tuple(counts))) is None:
        ordered = key_cache[tk] = tuple(sorted(counts))
    body = ",\n".join([f"{cid_pfx[k]}{tbl[v] if (v := counts[k]) < lim else v}" for k in ordered])
    return f"{{\n{body}\n      }}"


def _write_triage_json(
    write: WriteFn, slices: Sequence[TriageSlice], paths: dict[str, str], cid_pfx: dict[str, str], enc: EncFn
) -> None:
    if not slices:
        write("[]")
        return
    paths_get, lines_tbl, limit, sep = paths.get, LINE_STRINGS, LINE_LIMIT, ""
    key_cache: KeyCache = {}
    write("[\n")
    for path, start, end, fix_counts, verify_counts, _ in slices:
        ep = paths_get(path) or _enc_str(path, enc)
        fix = _counts_json(fix_counts, cid_pfx, key_cache)
        ver = _counts_json(verify_counts, cid_pfx, key_cache) if verify_counts else "{}"
        nf, distinct = end - start, len(fix_counts)
        write(
            f'{sep}    {{\n      "path": {ep},\n      "distinct_checks": {lines_tbl[distinct] if distinct < limit else distinct},\n'
            f'      "findings": {lines_tbl[nf] if nf < limit else nf},\n      "fix": {fix},\n      "verify": {ver}\n    }}'
        )
        sep = ",\n"
    write("\n  ]")


def write_findings_and_triage_json(
    write: WriteFn,
    findings: Sequence[Finding],
    slices: Sequence[TriageSlice],
    stop: int,
    *,
    snippet_for: SnippetFn,
    check_ids: Iterable[str],
) -> None:
    enc = encode_basestring_ascii
    tables, paths = _build_tables(check_ids, enc), dict[str, str]()
    _write_findings_json(write, findings, slices, stop, snippet_for, tables, paths, enc)
    write(',\n  "triage": ')
    _write_triage_json(write, slices, paths, tables[4], enc)


@dataclass(frozen=True, slots=True)
class Limit:
    target: int
    hard: int

    def severity_for(self, measured: int) -> Severity | None:
        return Severity.ERROR if measured > self.hard else (Severity.WARNING if measured > self.target else None)

    def describe(self) -> str:
        return f"target {self.target}, hard limit {self.hard}"
