import sys
from dataclasses import replace

from pristine.catalog.check_listing import matches_selector, select_entries
from pristine.reports.findings import Finding, FindingKind
from pristine.reports.report import Report


def validate_selectors(selectors: list[str]) -> bool:
    if not selectors:
        return True
    _, unknown = select_entries(selectors)
    if unknown:
        sys.stderr.write(f"pristine: unknown check selector: {', '.join(unknown)}\n")
        return False
    return True


def filter_by_selectors(report: Report, selectors: list[str]) -> Report:
    if not selectors:
        return report
    kept = [
        finding
        for finding in report.findings
        if finding.kind is FindingKind.VERIFICATION
        or any(matches_selector(finding.check_id, selector) for selector in selectors)
    ]
    return replace(report, findings=kept)


def _in_changed_lines(finding: Finding, line_ranges: dict[str, set[int] | None]) -> bool:
    if finding.kind is FindingKind.VERIFICATION:
        return True
    if finding.path not in line_ranges:
        return False
    allowed = line_ranges[finding.path]
    return allowed is None or finding.line in allowed


def filter_by_diff_lines(report: Report, line_ranges: dict[str, set[int] | None] | None) -> Report:
    if line_ranges is None:
        return report
    return replace(report, findings=[finding for finding in report.findings if _in_changed_lines(finding, line_ranges)])
