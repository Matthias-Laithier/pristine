import json
from collections import Counter
from pathlib import Path

from pristine.reports.findings import Finding, FindingKind, Severity, finding_record
from pristine.reports.report import Report
from pristine.reports.triage import FileTriage, ranked_files

_FILE_LEVEL_CHECKS = frozenset({"STR-1", "STR-7", "STR-9", "STR-12", "SAFE-12", "PROJ-1"})
_FILE_LEVEL_FIRST_LINE_CHECKS = frozenset({"PROJ-3", "PROJ-4"})
NEXT_STEP = (
    "Resolve errors and verification gaps. Warnings need judgment. "
    "A clean scan establishes only the patterns listed by pristine checks."
)


def counted(count: int, noun: str) -> str:
    return f"{count} {noun}" if count == 1 else f"{count} {noun}s"


def summary(report: Report) -> dict[str, int]:
    return {
        "errors": report.count(Severity.ERROR),
        "warnings": report.count(Severity.WARNING),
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
    if 1 <= finding.line <= len(lines):
        snippet = lines[finding.line - 1].strip()
        return snippet or None
    return None


def _json_finding(finding: Finding, lines_by_path: dict[str, list[str]] | None) -> dict[str, object]:
    record = finding_record(finding)
    snippet = None if lines_by_path is None else _source_snippet(finding, lines_by_path)
    if snippet is not None:
        record["snippet"] = snippet
    return record


def render_json(report: Report, limit: int | None, *, context: bool = False) -> str:
    shown = report.findings[:limit]
    omitted = len(report.findings) - len(shown)
    lines_by_path: dict[str, list[str]] | None = {} if context else None
    document = {
        "verification_status": "incomplete" if report.verification_failed else "complete",
        "summary": json_summary(report, omitted),
        "findings": [_json_finding(finding, lines_by_path) for finding in shown],
        "triage": [_triage_record(file) for file in ranked_files(report.findings)],
        "unchecked": [{"path": path, "reason": reason} for path, reason in report.unchecked.items()],
        "skipped": [{"path": path, "reason": reason} for path, reason in report.skipped.items()],
        "unsupported": list(report.unsupported),
        "missing": report.missing,
        "next_step": NEXT_STEP,
    }
    return json.dumps(document, indent=2)


def json_summary(report: Report, omitted: int) -> dict[str, object]:
    data: dict[str, object] = {
        **summary(report),
        "unsupported_files": len(report.unsupported),
        "verification_failures": report.verification_failures,
        "by_check": report.by_check(),
        "omitted": omitted,
    }
    if report.suppressed:
        data["suppressed"] = report.suppressed
    return data


def render_text(report: Report, limit: int | None, *, context: bool = False) -> str:
    lines = _render_triage(report, limit, context=context)
    lines += [f"missing: {path}" for path in report.missing]
    lines += [f"unchecked: {path} ({reason})" for path, reason in report.unchecked.items()]
    skipped_reasons = Counter(report.skipped.values())
    lines += [f"skipped: {counted(count, 'file')}, {reason}" for reason, count in sorted(skipped_reasons.items())]
    if lines:
        lines.append("")
    lines += _render_summary(report)
    return "\n".join(lines)


def _render_summary(report: Report) -> list[str]:
    counts = summary(report)
    groups = (
        ("summary", ("errors", "warnings")),
        ("files", ("checked_files", "unchecked_files", "skipped_files", "missing_paths")),
    )
    lines = ["Mechanical checks"] + [
        f"{label}: " + ", ".join(counted(counts[key], key.replace("_", " ").removesuffix("s")) for key in keys)
        for label, keys in groups
    ]
    if report.findings:
        lines.append("by check: " + ", ".join(f"{check_id} {count}" for check_id, count in report.by_check().items()))
    if report.suppressed:
        lines.append(f"suppressed: {counted(report.suppressed, 'finding')}")
    lines.append(
        "verification: "
        + ("incomplete" if report.verification_failed else "complete")
        + f", {report.verification_failures} failures"
    )
    return lines


def _triage_record(file: FileTriage) -> dict[str, object]:
    return {
        "path": file.path,
        "distinct_checks": file.distinct_checks,
        "findings": len(file.findings),
        "fix": file.by_check(FindingKind.CODE),
        "verify": file.by_check(FindingKind.VERIFICATION),
    }


def _file_overview(file: FileTriage) -> str:
    severity_counts = Counter(finding.severity for finding in file.findings)
    overview = [
        ", ".join(counted(severity_counts[severity], severity) for severity in Severity if severity_counts[severity])
    ]
    if checks := file.by_check(FindingKind.CODE):
        overview.append("fix " + ", ".join(checks))
    if checks := file.by_check(FindingKind.VERIFICATION):
        overview.append("verify " + ", ".join(checks))
    return f"{file.path}\n  " + "; ".join(overview)


def _render_finding(finding: Finding, lines_by_path: dict[str, list[str]] | None = None) -> list[str]:
    location = "file" if _is_file_level(finding) else f"line {finding.line}"
    action = "verify " if finding.kind is FindingKind.VERIFICATION else ""
    rendered = [f"  - {location}: {action}{finding.check_id} {finding.severity}: {finding.message}"]
    snippet = None if lines_by_path is None else _source_snippet(finding, lines_by_path)
    if snippet is not None:
        rendered.append(f"      | {snippet}")
    return rendered


def _render_triage(report: Report, limit: int | None, *, context: bool = False) -> list[str]:
    if not report.findings:
        return []
    lines: list[str] = ["Findings (ranked by distinct code checks, then path)"]
    remaining = len(report.findings) if limit is None else limit
    omitted: Counter[str] = Counter()
    lines_by_path: dict[str, list[str]] | None = {} if context else None
    for file in ranked_files(report.findings):
        shown = file.findings[:remaining]
        remaining -= len(shown)
        lines += ["", _file_overview(file)]
        for finding in shown:
            lines.extend(_render_finding(finding, lines_by_path))
        omitted.update(finding.check_id for finding in file.findings[len(shown) :])
    if omitted:
        omitted_checks = ", ".join(f"{check_id} {count}" for check_id, count in sorted(omitted.items()))
        advice = "raise --max or remove --max to see them all"
        lines.append(f"... {counted(sum(omitted.values()), 'more finding')} omitted ({omitted_checks}); {advice}")
    return lines
