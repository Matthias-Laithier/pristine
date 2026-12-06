from collections import Counter
from collections.abc import Mapping, Sequence
lazy import io
lazy import json
lazy from pathlib import Path

from pristine.reports.findings import Finding, FindingKind, TriageSlice, write_findings_and_triage_json
from pristine.reports.report import Report, ReportTotals, ordered_checks
from pristine.reports.triage import DependencyEdge, ranked_groups

type Edges = Sequence[DependencyEdge] | None
type LineMap = dict[str, list[str]] | None
type CountMap = dict[str, int] | None
_PAIR = 2
_FILE_LEVEL_CHECKS = frozenset({"STR-1", "STR-7", "STR-9", "STR-12", "SAFE-12", "PROJ-1"})
_FILE_LEVEL_FIRST_LINE_CHECKS = frozenset({"PROJ-3", "PROJ-4"})
NEXT_STEP = (
    "Resolve errors and verification gaps. Warnings need judgment. "
    "A clean scan establishes only the patterns listed by pristine checks."
)


def counted(count: int, noun: str) -> str:
    return f"{count} {noun}" if count == 1 else f"{count} {noun}s"


def summary(report: Report, *, totals: ReportTotals | None = None) -> dict[str, int]:
    t = report.totals() if totals is None else totals
    return {
        "errors": t.errors,
        "warnings": t.warnings,
        "checked_files": report.checked_files,
        "unchecked_files": len(report.unchecked),
        "skipped_files": len(report.skipped),
        "missing_paths": len(report.missing),
    }


def json_summary(report: Report, omitted: int, *, totals: ReportTotals | None = None) -> dict[str, object]:
    t = report.totals() if totals is None else totals
    data: dict[str, object] = {
        **summary(report, totals=t),
        "unsupported_files": len(report.unsupported),
        "verification_failures": t.verification_failures,
        "by_check": t.by_check,
        "omitted": omitted,
    }
    if report.suppressed:
        data["suppressed"] = report.suppressed
    return data


def _source_snippet(finding: Finding, lines_by_path: dict[str, list[str]]) -> str | None:
    path, ln, cid, _, _, kind = finding
    first = ln == 1 and (kind is FindingKind.VERIFICATION or cid in _FILE_LEVEL_FIRST_LINE_CHECKS)
    if ln <= 0 or cid in _FILE_LEVEL_CHECKS or first:
        return None
    if path not in lines_by_path:
        try:
            lines_by_path[path] = Path(path).read_text(errors="replace").splitlines()
        except OSError:
            lines_by_path[path] = []
    lines = lines_by_path[path]
    return (lines[ln - 1].strip() or None) if 1 <= ln <= len(lines) else None


def _json_envelope(report: Report, totals: ReportTotals, omitted: int) -> tuple[str, str]:
    status = "incomplete" if totals.verification_failures else "complete"
    head_doc = {"verification_status": status, "summary": json_summary(report, omitted, totals=totals)}
    tail_doc = {
        "unchecked": [{"path": p, "reason": r} for p, r in report.unchecked.items()],
        "skipped": [{"path": p, "reason": r} for p, r in report.skipped.items()],
        "unsupported": list(report.unsupported),
        "missing": report.missing,
        "next_step": NEXT_STEP,
    }
    dump = json.dumps
    return dump(head_doc, indent=2, check_circular=False)[:-2], dump(tail_doc, indent=2, check_circular=False)[2:]


def _ranked(report: Report, order: str, edges: Edges) -> tuple[list[Finding], list[TriageSlice], ReportTotals]:
    backing, groups, errors, ver, counts = ranked_groups(report.findings, edges=edges, order=order)
    t = ReportTotals(errors, len(report.findings) - errors, report.unchecked_failures + ver, ordered_checks(counts))
    return backing, groups, t


def render_json(
    report: Report, limit: int | None, *, context: bool = False, triage_order: str = "density", edges: Edges = None
) -> str:
    backing, groups, totals = _ranked(report, triage_order, edges)
    stop = len(range(len(report.findings))[:limit])
    head, tail = _json_envelope(report, totals, len(report.findings) - stop)
    lines_by_path: dict[str, list[str]] = {}
    snippet_for = (lambda f: _source_snippet(f, lines_by_path)) if context else None
    buf = io.StringIO()
    buf.write(head + ',\n  "findings": ')
    write_findings_and_triage_json(buf.write, backing, groups, stop, snippet_for=snippet_for, check_ids=totals.by_check)
    buf.write(",\n" + tail)
    return buf.getvalue()


def render_text(
    report: Report, limit: int | None, *, context: bool = False, triage_order: str = "density", edges: Edges = None
) -> str:
    backing, groups, totals = _ranked(report, triage_order, edges)
    lines = _render_triage(backing, groups, totals, limit, {} if context else None, triage_order)
    lines.extend(f"missing: {p}" for p in report.missing)
    lines.extend(f"unchecked: {p} ({r})" for p, r in report.unchecked.items())
    lines.extend(f"skipped: {counted(n, 'file')}, {r}" for r, n in sorted(Counter(report.skipped.values()).items()))
    if lines:
        lines.append("")
    return "\n".join(lines + _render_summary(report, totals=totals))


def _render_summary(report: Report, *, totals: ReportTotals | None = None) -> list[str]:
    t = report.totals() if totals is None else totals
    c = summary(report, totals=t)
    files = ", ".join(
        counted(c[k], k.replace("_", " ").removesuffix("s"))
        for k in ("checked_files", "unchecked_files", "skipped_files", "missing_paths")
    )
    lines = [
        "Mechanical checks",
        f"summary: {counted(c['errors'], 'error')}, {counted(c['warnings'], 'warning')}",
        f"files: {files}",
    ]
    if report.findings:
        lines.append("by check: " + ", ".join(f"{cid} {n}" for cid, n in t.by_check.items()))
    if report.suppressed:
        lines.append(f"suppressed: {counted(report.suppressed, 'finding')}")
    status = "incomplete" if t.verification_failures else "complete"
    return [*lines, f"verification: {status}, {t.verification_failures} failures"]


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
    if fix and not verify:
        return f"{path}\n  {sev}; fix {_sorted_check_names(fix, cache)}"
    tail = f"; fix {_sorted_check_names(fix, cache)}" if fix else ""
    return f"{path}\n  {sev}{tail}" + (f"; verify {_sorted_check_names(verify, cache)}" if verify else "")


def _append_shown(lines: list[str], items: Sequence[Finding], lines_by_path: LineMap, shown_counts: CountMap) -> None:
    append, gap = lines.append, FindingKind.VERIFICATION
    file_c, first_c = _FILE_LEVEL_CHECKS, _FILE_LEVEL_FIRST_LINE_CHECKS
    for finding in items:
        _, ln, cid, sev, msg, kind = finding
        is_file = ln <= 0 or cid in file_c or (ln == 1 and (kind is gap or cid in first_c))
        append(f"  - {'file' if is_file else f'line {ln}'}: {'verify ' if kind is gap else ''}{cid} {sev}: {msg}")
        if lines_by_path is not None and (snippet := _source_snippet(finding, lines_by_path)) is not None:
            append(f"      | {snippet}")
        if shown_counts is not None:
            shown_counts[cid] = shown_counts.get(cid, 0) + 1


def _omitted_line(totals: Mapping[str, int], shown: Mapping[str, int]) -> str | None:
    if not (omitted := {c: rem for c, n in totals.items() if (rem := n - shown.get(c, 0)) > 0}):
        return None
    checks = ", ".join(f"{cid} {cnt}" for cid, cnt in sorted(omitted.items()))
    return f"... {counted(sum(omitted.values()), 'more finding')} omitted ({checks}); raise --max or remove --max to see them all"


def _render_triage(
    findings: Sequence[Finding],
    ranked: Sequence[TriageSlice],
    totals: ReportTotals,
    limit: int | None,
    lines_by_path: LineMap,
    order: str,
) -> list[str]:
    if not ranked:
        return []
    label = "dependency layer, then fan-in" if order == "topo" else "distinct code checks, then path"
    lines, remaining = [f"Findings (ranked by {label})"], len(findings) if limit is None else max(0, limit)
    shown_counts: CountMap = {} if remaining < len(findings) else None
    key_cache: dict[tuple[str, ...], str] = {}
    for entry in ranked:
        lines.extend(("", _file_overview(entry, key_cache)))
        if remaining <= 0:
            continue
        take = min(entry[2] - entry[1], remaining)
        remaining -= take
        _append_shown(lines, findings[entry[1] : entry[1] + take], lines_by_path, shown_counts)
    if shown_counts is not None and (footer := _omitted_line(totals.by_check, shown_counts)) is not None:
        lines.append(footer)
    return lines
