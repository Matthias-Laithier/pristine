from collections import Counter
from collections.abc import Sequence
lazy import io
lazy import json

from pristine.cli.triage_text import Ranked, SnippetCache, counted, render_triage, unsupported_lines
from pristine.reports.findings import write_findings_and_triage_json as _write_json
from pristine.reports.report import Report, ReportTotals, ordered_checks
from pristine.reports.triage import DependencyEdge, ranked_groups

type Edges = Sequence[DependencyEdge] | None
NEXT_STEP = (
    "Resolve errors and verification gaps. Warnings need judgment. "
    "A clean scan establishes only the patterns listed by pristine checks."
)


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
    return {
        **summary(report, totals=t),
        "unsupported_files": len(report.unsupported),
        "verification_failures": t.verification_failures,
        "by_check": t.by_check,
        "omitted": omitted,
    }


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


def _ranked(report: Report, order: str, edges: Edges) -> Ranked:
    backing, groups, errors, ver, counts = ranked_groups(report.findings, edges=edges, order=order)
    t = ReportTotals(errors, len(report.findings) - errors, report.unchecked_failures + ver, ordered_checks(counts))
    return backing, groups, t


def render_json(
    report: Report, limit: int | None, *, context: bool = False, triage_order: str = "density", edges: Edges = None
) -> str:
    backing, groups, totals = _ranked(report, triage_order, edges)
    stop = len(range(len(report.findings))[:limit])
    head, tail = _json_envelope(report, totals, len(report.findings) - stop)
    buf = io.StringIO()
    snippet_for = SnippetCache().for_finding if context else None
    buf.write(head + ',\n  "findings": ')
    _write_json(buf.write, backing, groups, stop, snippet_for=snippet_for, check_ids=totals.by_check)
    buf.write(",\n" + tail)
    return buf.getvalue()


def render_text(
    report: Report, limit: int | None, *, context: bool = False, triage_order: str = "density", edges: Edges = None
) -> str:
    ranked = _ranked(report, triage_order, edges)
    lines = render_triage(ranked, limit, SnippetCache() if context else None, triage_order)
    lines.extend(f"missing: {p}" for p in report.missing)
    lines.extend(f"unchecked: {p} ({r})" for p, r in report.unchecked.items() if p not in report.unsupported)
    lines.extend(unsupported_lines(report.unsupported))
    lines.extend(f"skipped: {counted(n, 'file')}, {r}" for r, n in sorted(Counter(report.skipped.values()).items()))
    if lines:
        lines.append("")
    lines.extend(_render_summary(report, totals=ranked[2]))
    return "\n".join(lines)


def _render_summary(report: Report, *, totals: ReportTotals | None = None) -> list[str]:
    t = report.totals() if totals is None else totals
    c = summary(report, totals=t)
    keys = ("checked_files", "unchecked_files", "skipped_files", "missing_paths")
    files = ", ".join(counted(c[k], k.replace("_", " ").removesuffix("s")) for k in keys)
    hdr = f"summary: {counted(c['errors'], 'error')}, {counted(c['warnings'], 'warning')}"
    lines = ["Mechanical checks", hdr, f"files: {files}"]
    if report.findings:
        lines.append("by check: " + ", ".join(f"{cid} {n}" for cid, n in t.by_check.items()))
    status = "incomplete" if t.verification_failures else "complete"
    return [*lines, f"verification: {status}, {t.verification_failures} failures"]
