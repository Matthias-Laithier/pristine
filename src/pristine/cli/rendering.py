from collections import Counter
from collections.abc import Sequence
lazy import io
lazy import json
lazy from pathlib import Path

from pristine.reports.findings import Finding, FindingKind, Severity, write_findings_and_triage_json
from pristine.reports.report import Report, ReportTotals, totals_from_triage
from pristine.reports.triage import DependencyEdge, FileTriage, ranked_files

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


def _is_file_level(finding: Finding) -> bool:
    return (
        finding[1] <= 0
        or finding[2] in _FILE_LEVEL_CHECKS
        or (finding[1] == 1 and (finding[5] is FindingKind.VERIFICATION or finding[2] in _FILE_LEVEL_FIRST_LINE_CHECKS))
    )


def _source_snippet(finding: Finding, lines_by_path: dict[str, list[str]]) -> str | None:
    if _is_file_level(finding):
        return None
    if finding[0] not in lines_by_path:
        try:
            lines_by_path[finding[0]] = Path(finding[0]).read_text(errors="replace").splitlines()
        except OSError:
            lines_by_path[finding[0]] = []
    lines = lines_by_path[finding[0]]
    return (lines[finding[1] - 1].strip() or None) if 1 <= finding[1] <= len(lines) else None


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
    return (
        json.dumps(head_doc, indent=2, check_circular=False)[:-2],
        json.dumps(tail_doc, indent=2, check_circular=False)[2:],
    )


def render_json(
    report: Report,
    limit: int | None,
    *,
    context: bool = False,
    triage_order: str = "density",
    edges: Sequence[DependencyEdge] | None = None,
) -> str:
    ranked = ranked_files(report.findings, edges=edges, order=triage_order)
    stop = len(range(len(report.findings))[:limit])
    head, tail = _json_envelope(report, totals_from_triage(report, ranked), len(report.findings) - stop)
    lines_by_path: dict[str, list[str]] = {}
    snippet_for = (lambda f: _source_snippet(f, lines_by_path)) if context else None
    buf = io.StringIO()
    buf.write(head + ',\n  "findings": ')
    groups = ((f.path, f.findings) for f in ranked)
    rows = [(f.path, f.distinct_checks, len(f.findings), f.fix_counts, f.verify_counts) for f in ranked]
    write_findings_and_triage_json(buf.write, groups, rows, stop, snippet_for=snippet_for)
    buf.write(",\n" + tail)
    return buf.getvalue()


def render_text(
    report: Report,
    limit: int | None,
    *,
    context: bool = False,
    triage_order: str = "density",
    edges: Sequence[DependencyEdge] | None = None,
) -> str:
    ranked = ranked_files(report.findings, edges=edges, order=triage_order)
    lines = _render_triage(report, ranked, limit, context=context, triage_order=triage_order)
    lines += [
        *(f"missing: {p}" for p in report.missing),
        *(f"unchecked: {p} ({r})" for p, r in report.unchecked.items()),
    ]
    lines += [f"skipped: {counted(n, 'file')}, {r}" for r, n in sorted(Counter(report.skipped.values()).items())]
    if lines:
        lines.append("")
    return "\n".join(lines + _render_summary(report, totals=totals_from_triage(report, ranked)))


def _render_summary(report: Report, *, totals: ReportTotals | None = None) -> list[str]:
    t = report.totals() if totals is None else totals
    c = summary(report, totals=t)
    groups = (
        ("summary", ("errors", "warnings")),
        ("files", ("checked_files", "unchecked_files", "skipped_files", "missing_paths")),
    )
    lines = ["Mechanical checks"] + [
        f"{label}: " + ", ".join(counted(c[k], k.replace("_", " ").removesuffix("s")) for k in keys)
        for label, keys in groups
    ]
    if report.findings:
        lines.append("by check: " + ", ".join(f"{cid} {n}" for cid, n in t.by_check.items()))
    if report.suppressed:
        lines.append(f"suppressed: {counted(report.suppressed, 'finding')}")
    status = "incomplete" if t.verification_failures else "complete"
    return [*lines, f"verification: {status}, {t.verification_failures} failures"]


def _file_overview(file: FileTriage) -> str:
    warns = len(file.findings) - file.errors
    sev = [counted(n, s) for n, s in ((file.errors, Severity.ERROR), (warns, Severity.WARNING)) if n]
    parts = [", ".join(sev)]
    if fix := file.fix_counts:
        parts.append("fix " + ", ".join(fix if len(fix) <= 1 else sorted(fix)))
    if verify := file.verify_counts:
        parts.append("verify " + ", ".join(verify if len(verify) <= 1 else sorted(verify)))
    return f"{file.path}\n  " + "; ".join(parts)


def _render_finding(finding: Finding, lines_by_path: dict[str, list[str]] | None = None) -> list[str]:
    loc = "file" if _is_file_level(finding) else f"line {finding[1]}"
    prefix = "verify " if finding[5] is FindingKind.VERIFICATION else ""
    out = [f"  - {loc}: {prefix}{finding[2]} {finding[3]}: {finding[4]}"]
    snippet = None if lines_by_path is None else _source_snippet(finding, lines_by_path)
    return out if snippet is None else [*out, f"      | {snippet}"]


def _add_omitted_file(omitted: dict[str, int], file: FileTriage) -> None:
    for counts in (file.fix_counts, file.verify_counts):
        for cid, count in counts.items():
            omitted[cid] = omitted.get(cid, 0) + count


def _render_triage(
    report: Report,
    ranked: Sequence[FileTriage],
    limit: int | None,
    *,
    context: bool = False,
    triage_order: str = "density",
) -> list[str]:
    if not ranked:
        return []
    label = "dependency layer, then fan-in" if triage_order == "topo" else "distinct code checks, then path"
    lines = [f"Findings (ranked by {label})"]
    remaining, omitted = len(report.findings) if limit is None else limit, dict[str, int]()
    lines_by_path: dict[str, list[str]] | None = {} if context else None
    for file in ranked:
        lines.extend(("", _file_overview(file)))
        if remaining <= 0:
            _add_omitted_file(omitted, file)
            continue
        shown = file.findings[:remaining]
        remaining -= len(shown)
        lines.extend(row for finding in shown for row in _render_finding(finding, lines_by_path))
        for finding in file.findings[len(shown) :]:
            omitted[finding[2]] = omitted.get(finding[2], 0) + 1
    if omitted:
        checks = ", ".join(f"{cid} {cnt}" for cid, cnt in sorted(omitted.items()))
        lines.append(
            f"... {counted(sum(omitted.values()), 'more finding')} omitted ({checks}); raise --max or remove --max to see them all"
        )
    return lines
