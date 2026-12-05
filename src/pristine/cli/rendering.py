from collections import Counter
from collections.abc import Sequence
from itertools import chain, islice
lazy import json
lazy from pathlib import Path

from pristine.reports.findings import Finding, FindingKind, Severity, finding_record
from pristine.reports.report import Report, ReportTotals
from pristine.reports.triage import DependencyEdge, FileTriage, ranked_files, triage_record

_FILE_LEVEL_CHECKS = frozenset({"STR-1", "STR-7", "STR-9", "STR-12", "SAFE-12", "PROJ-1"})
_FILE_LEVEL_FIRST_LINE_CHECKS = frozenset({"PROJ-3", "PROJ-4"})
NEXT_STEP = (
    "Resolve errors and verification gaps. Warnings need judgment. "
    "A clean scan establishes only the patterns listed by pristine checks."
)


def counted(count: int, noun: str) -> str:
    return f"{count} {noun}" if count == 1 else f"{count} {noun}s"


def summary(report: Report) -> dict[str, int]:
    return _summary(report, report.totals())


def _summary(report: Report, totals: ReportTotals) -> dict[str, int]:
    return {
        "errors": totals.errors,
        "warnings": totals.warnings,
        "checked_files": report.checked_files,
        "unchecked_files": len(report.unchecked),
        "skipped_files": len(report.skipped),
        "missing_paths": len(report.missing),
    }


def _is_file_level(finding: Finding) -> bool:
    return (
        finding.line <= 0
        or finding.check_id in _FILE_LEVEL_CHECKS
        or (
            finding.line == 1
            and (finding.kind is FindingKind.VERIFICATION or finding.check_id in _FILE_LEVEL_FIRST_LINE_CHECKS)
        )
    )


def _source_snippet(finding: Finding, lines_by_path: dict[str, list[str]]) -> str | None:
    if _is_file_level(finding):
        return None
    if finding.path not in lines_by_path:
        try:
            lines_by_path[finding.path] = Path(finding.path).read_text(errors="replace").splitlines()
        except OSError:
            lines_by_path[finding.path] = []
    lines = lines_by_path[finding.path]
    return (lines[finding.line - 1].strip() or None) if 1 <= finding.line <= len(lines) else None


def _json_finding(finding: Finding, lines_by_path: dict[str, list[str]] | None) -> dict[str, object]:
    record = finding_record(finding)
    snippet = None if lines_by_path is None else _source_snippet(finding, lines_by_path)
    if snippet is not None:
        record["snippet"] = snippet
    return record


def render_json(
    report: Report,
    limit: int | None,
    *,
    context: bool = False,
    triage_order: str = "density",
    edges: Sequence[DependencyEdge] | None = None,
) -> str:
    ranked = ranked_files(report.findings, edges=edges, order=triage_order)
    size = len(report.findings)
    stop = size if limit is None else len(range(size)[:limit])
    shown = islice(chain.from_iterable(file.findings for file in ranked), stop)
    lines_by_path: dict[str, list[str]] | None = {} if context else None
    totals = report.totals()
    document = {
        "verification_status": "incomplete" if totals.verification_failures else "complete",
        "summary": _json_summary(report, size - stop, totals),
        "findings": [_json_finding(finding, lines_by_path) for finding in shown],
        "triage": [triage_record(file) for file in ranked],
        "unchecked": [{"path": path, "reason": reason} for path, reason in report.unchecked.items()],
        "skipped": [{"path": path, "reason": reason} for path, reason in report.skipped.items()],
        "unsupported": list(report.unsupported),
        "missing": report.missing,
        "next_step": NEXT_STEP,
    }
    return json.dumps(document, indent=2)


def json_summary(report: Report, omitted: int) -> dict[str, object]:
    return _json_summary(report, omitted, report.totals())


def _json_summary(report: Report, omitted: int, totals: ReportTotals) -> dict[str, object]:
    data: dict[str, object] = {
        **_summary(report, totals),
        "unsupported_files": len(report.unsupported),
        "verification_failures": totals.verification_failures,
        "by_check": totals.by_check,
        "omitted": omitted,
    }
    if report.suppressed:
        data["suppressed"] = report.suppressed
    return data


def render_text(
    report: Report,
    limit: int | None,
    *,
    context: bool = False,
    triage_order: str = "density",
    edges: Sequence[DependencyEdge] | None = None,
) -> str:
    lines = _render_triage(report, limit, context=context, triage_order=triage_order, edges=edges)
    lines += [f"missing: {path}" for path in report.missing]
    lines += [f"unchecked: {path} ({reason})" for path, reason in report.unchecked.items()]
    lines += [
        f"skipped: {counted(count, 'file')}, {reason}"
        for reason, count in sorted(Counter(report.skipped.values()).items())
    ]
    if lines:
        lines.append("")
    return "\n".join(lines + _render_summary(report))


def _render_summary(report: Report) -> list[str]:
    totals = report.totals()
    counts = _summary(report, totals)
    groups = (
        ("summary", ("errors", "warnings")),
        ("files", ("checked_files", "unchecked_files", "skipped_files", "missing_paths")),
    )
    lines = ["Mechanical checks"] + [
        f"{label}: " + ", ".join(counted(counts[k], k.replace("_", " ").removesuffix("s")) for k in keys)
        for label, keys in groups
    ]
    if report.findings:
        lines.append("by check: " + ", ".join(f"{cid} {n}" for cid, n in totals.by_check.items()))
    if report.suppressed:
        lines.append(f"suppressed: {counted(report.suppressed, 'finding')}")
    status = "incomplete" if totals.verification_failures else "complete"
    lines.append(f"verification: {status}, {totals.verification_failures} failures")
    return lines


def _file_overview(file: FileTriage) -> str:
    counts = Counter(finding.severity for finding in file.findings)
    parts = [", ".join(counted(counts[s], s) for s in Severity if counts[s])]
    if checks := file.by_check(FindingKind.CODE):
        parts.append("fix " + ", ".join(checks))
    if checks := file.by_check(FindingKind.VERIFICATION):
        parts.append("verify " + ", ".join(checks))
    return f"{file.path}\n  " + "; ".join(parts)


def _render_finding(finding: Finding, lines_by_path: dict[str, list[str]] | None = None) -> list[str]:
    loc = "file" if _is_file_level(finding) else f"line {finding.line}"
    prefix = "verify " if finding.kind is FindingKind.VERIFICATION else ""
    out = [f"  - {loc}: {prefix}{finding.check_id} {finding.severity}: {finding.message}"]
    snippet = None if lines_by_path is None else _source_snippet(finding, lines_by_path)
    return out if snippet is None else [*out, f"      | {snippet}"]


def _render_triage(
    report: Report,
    limit: int | None,
    *,
    context: bool = False,
    triage_order: str = "density",
    edges: Sequence[DependencyEdge] | None = None,
) -> list[str]:
    if not report.findings:
        return []
    label = "dependency layer, then fan-in" if triage_order == "topo" else "distinct code checks, then path"
    lines: list[str] = [f"Findings (ranked by {label})"]
    remaining, omitted = (len(report.findings) if limit is None else limit), Counter[str]()
    lines_by_path: dict[str, list[str]] | None = {} if context else None
    for file in ranked_files(report.findings, edges=edges, order=triage_order):
        shown = file.findings[:remaining]
        remaining -= len(shown)
        lines += [
            "",
            _file_overview(file),
            *(row for finding in shown for row in _render_finding(finding, lines_by_path)),
        ]
        omitted.update(finding.check_id for finding in file.findings[len(shown) :])
    if omitted:
        omitted_checks = ", ".join(f"{check_id} {count}" for check_id, count in sorted(omitted.items()))
        lines.append(
            f"... {counted(sum(omitted.values()), 'more finding')} omitted ({omitted_checks}); raise --max or remove --max to see them all"
        )
    return lines
