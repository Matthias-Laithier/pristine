from collections import Counter
from collections.abc import Mapping
lazy from pathlib import Path

from pristine.reports.findings import LINE_LIMIT, LINE_STRINGS, Finding, FindingKind, Severity, TriageSlice
from pristine.reports.report import ReportTotals

type CountMap = dict[str, int] | None
type MidPair = tuple[dict[str, str], dict[str, str]]
type Ranked = tuple[list[Finding], list[TriageSlice], ReportTotals]
_PAIR = 2
_MAX_OMITTED_OVERVIEWS = 20
_TOP_UNSUPPORTED_EXTS = 8
_FILE_LEVEL_CHECKS = frozenset({"STR-1", "STR-7", "STR-9", "STR-12", "SAFE-12", "PROJ-1"})
_FILE_LEVEL_FIRST_LINE_CHECKS = frozenset({"PROJ-3", "PROJ-4"})


def counted(count: int, noun: str) -> str:
    return f"{count} {noun}" if count == 1 else f"{count} {noun}s"


class SnippetCache:
    def __init__(self) -> None:
        self._lines: dict[str, list[str]] = {}

    def for_finding(self, finding: Finding) -> str | None:
        path, ln, cid, _, _, kind = finding
        first = ln == 1 and (kind is FindingKind.VERIFICATION or cid in _FILE_LEVEL_FIRST_LINE_CHECKS)
        if ln <= 0 or cid in _FILE_LEVEL_CHECKS or first:
            return None
        if path not in self._lines:
            try:
                self._lines[path] = Path(path).read_text(errors="replace").splitlines()
            except OSError:
                self._lines[path] = []
        lines = self._lines[path]
        return (lines[ln - 1].strip() or None) if 1 <= ln <= len(lines) else None


def _top_extension_summary(paths: list[str]) -> str:
    exts = Counter(Path(p).suffix.lower() or Path(p).name for p in paths)
    ranked = sorted(exts.items(), key=lambda kv: (-kv[1], kv[0]))[:_TOP_UNSUPPORTED_EXTS]
    return ", ".join(f"{ext} {n}" for ext, n in ranked)


def unsupported_lines(unsupported: Mapping[str, str]) -> list[str]:
    if not unsupported:
        return []
    by_reason: dict[str, list[str]] = {}
    for path, reason in unsupported.items():
        by_reason.setdefault(reason, []).append(path)
    lines: list[str] = []
    for reason, paths in sorted(by_reason.items()):
        top = _top_extension_summary(paths)
        suffix = f" ({top})" if top else ""
        lines.append(f"unsupported: {counted(len(paths), 'file')}, {reason}{suffix}")
    return lines


def _sorted_check_names(counts: Mapping[str, int], cache: dict[tuple[str, ...], str]) -> str:
    if len(counts) == 1:
        return next(iter(counts))
    if len(counts) == _PAIR:
        a, b = counts
        return f"{b}, {a}" if a > b else f"{a}, {b}"
    key = tuple(counts)
    return cache.get(key) or cache.setdefault(key, ", ".join(sorted(counts)))


def _file_overview(entry: TriageSlice, cache: dict[tuple[str, ...], str]) -> str:
    path, start, end, fix, verify, errs = entry
    warns = (end - start) - errs
    e_s = f"{errs} {'error' if errs == 1 else 'errors'}" if errs else ""
    w_s = f"{warns} {'warning' if warns == 1 else 'warnings'}" if warns else ""
    sev = f"{e_s}, {w_s}" if e_s and w_s else (e_s or w_s)
    tail = f"; fix {_sorted_check_names(fix, cache)}" if fix else ""
    return f"{path}\n  {sev}{tail}" + (f"; verify {_sorted_check_names(verify, cache)}" if verify else "")


def _append_shown(
    lines: list[str], items: list[Finding], snippets: SnippetCache | None, shown: CountMap, mids: MidPair | None
) -> None:
    file_c, first_c = _FILE_LEVEL_CHECKS, _FILE_LEVEL_FIRST_LINE_CHECKS
    if mids is not None:
        err_m, warn_m, err, tbl, lim = mids[0], mids[1], Severity.ERROR, LINE_STRINGS, LINE_LIMIT
        lines.extend(
            [
                f"  - file{(err_m if sev is err else warn_m)[cid]}{msg}"
                if ln <= 0 or cid in file_c or (ln == 1 and cid in first_c)
                else f"  - line {tbl[ln] if ln < lim else ln}{(err_m if sev is err else warn_m)[cid]}{msg}"
                for _, ln, cid, sev, msg, _ in items
            ]
        )
        return
    append, gap = lines.append, FindingKind.VERIFICATION
    for finding in items:
        _, ln, cid, sev, msg, kind = finding
        is_file = ln <= 0 or cid in file_c or (ln == 1 and (kind is gap or cid in first_c))
        append(f"  - {'file' if is_file else f'line {ln}'}: {'verify ' if kind is gap else ''}{cid} {sev}: {msg}")
        if snippets is not None and (snippet := snippets.for_finding(finding)) is not None:
            append(f"      | {snippet}")
        if shown is not None:
            shown[cid] = shown.get(cid, 0) + 1


def _omitted_notice(totals: ReportTotals, shown: dict[str, int], omitted_overviews: int) -> str | None:
    omitted = {c: r for c, n in totals.by_check.items() if (r := n - shown.get(c, 0)) > 0}
    if not omitted:
        return None
    more = counted(sum(omitted.values()), "more finding")
    hidden = max(0, omitted_overviews - _MAX_OMITTED_OVERVIEWS)
    extra_files = f" across {counted(hidden, 'more file')}" if hidden else ""
    checks = ", ".join(f"{c} {n}" for c, n in sorted(omitted.items()))
    return f"... {more}{extra_files} omitted ({checks}); raise --max or remove --max to see them all"


def _append_omitted_overview(
    lines: list[str], entry: TriageSlice, key_cache: dict[tuple[str, ...], str], omitted_overviews: int
) -> int:
    next_count = omitted_overviews + 1
    if next_count <= _MAX_OMITTED_OVERVIEWS:
        lines.extend(("", _file_overview(entry, key_cache)))
    return next_count


def render_triage(data: Ranked, limit: int | None, snippets: SnippetCache | None, order: str) -> list[str]:
    findings, ranked, totals = data
    if not ranked:
        return []
    label = "dependency layer, then fan-in" if order == "topo" else "distinct code checks, then path"
    lines, remaining = [f"Findings (ranked by {label})"], len(findings) if limit is None else max(0, limit)
    shown: CountMap = {} if remaining < len(findings) else None
    mids: MidPair | None = None
    if snippets is None and shown is None:
        mids = ({c: f": {c} error: " for c in totals.by_check}, {c: f": {c} warning: " for c in totals.by_check})
    key_cache: dict[tuple[str, ...], str] = {}
    omitted_overviews = 0
    for entry in ranked:
        if remaining <= 0:
            omitted_overviews = _append_omitted_overview(lines, entry, key_cache, omitted_overviews)
            continue
        lines.extend(("", _file_overview(entry, key_cache)))
        take = min(entry[2] - entry[1], remaining)
        remaining -= take
        _append_shown(lines, findings[entry[1] : entry[1] + take], snippets, shown, None if entry[4] else mids)
    if shown is not None and (notice := _omitted_notice(totals, shown, omitted_overviews)) is not None:
        lines.append(notice)
    return lines
