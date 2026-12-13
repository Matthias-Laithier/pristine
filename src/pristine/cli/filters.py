import argparse
import sys
from pathlib import Path
lazy from dataclasses import replace

from pristine.reports.findings import Finding, FindingKind
from pristine.reports.report import Report
lazy from pristine.catalog.check_listing import select_entries
lazy from pristine.contract.loading import cwd_exclude_patterns, load_contract
lazy from pristine.contract.schema import ContractError
lazy from pristine.files.discovery import discover_changed_files, discover_files
lazy from pristine.services.grammars import GrammarError, language_for
lazy from pristine.syntax.parsing import FunctionSpan, parse_file

EXIT_USAGE = 2
WHOLE_FILE_DIFF_CHECKS = frozenset(
    {"STR-1", "STR-7", "STR-9", "STR-12", "STR-15", "STR-19", "SAFE-12", "TEST-9"}
    | {"DEP-3", "DEP-6", "DEP-7", "DEP-8", "DEP-9", "DEP-10", "DEP-12", "DEP-13", "DEP-14", "DEP-15"}
)
FUNCTION_ANCHORED_CHECKS = frozenset({"STR-2", "STR-3", "TEST-7"})


def target_files(arguments: argparse.Namespace, excludes: list[str]) -> list[str] | None:
    if arguments.changed or arguments.diff is not None:
        return discover_changed_files(arguments.paths, excludes, arguments.diff)
    return discover_files(arguments.paths, excludes)


def graph_context_files(arguments: argparse.Namespace, excludes: list[str]) -> list[str] | None:
    if not arguments.changed and arguments.diff is None:
        return None
    return discover_files(arguments.paths or [Path(".")], excludes)


def validate_check_args(arguments: argparse.Namespace) -> int | None:
    if arguments.diff_lines and not arguments.changed and arguments.diff is None:
        sys.stderr.write("pristine: --diff-lines requires --changed or --diff REF\n")
        return EXIT_USAGE
    if not arguments.paths and not arguments.changed and arguments.diff is None:
        sys.stderr.write("pristine: provide at least one path, or pass --changed or --diff REF\n")
        return EXIT_USAGE
    return None if validate_selectors(arguments.only) else EXIT_USAGE


def contract_excludes(paths: list[Path]) -> tuple[list[str], Report | None]:
    anchor = next((path for path in paths if path.exists()), Path("."))
    try:
        contract = load_contract(anchor)
    except ContractError as error:
        return [], Report([], {error.path: error.message}, {}, 0, ())
    return cwd_exclude_patterns(contract.exclude, contract.root_dir), None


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
    normalized = tuple((selector.upper(), f"{selector.upper()}-") for selector in selectors)
    kept = [
        finding
        for finding in report.findings
        if finding.kind is FindingKind.VERIFICATION
        or any(finding.check_id == exact or finding.check_id.startswith(prefix) for exact, prefix in normalized)
    ]
    return replace(report, findings=kept)


def _function_spans(path: str) -> list[FunctionSpan]:
    file = Path(path)
    language = language_for(file)
    if language is None:
        return []
    try:
        return parse_file(path, file.read_text(errors="replace"), language).functions
    except OSError, GrammarError:
        return []


def _touches_function(finding: Finding, allowed: set[int], spans: list[FunctionSpan]) -> bool:
    is_nesting = finding.check_id == "STR-3"
    return any(
        span.start_line <= line <= span.end_line
        for span in spans
        if (span.start_line <= finding.line <= span.end_line if is_nesting else span.start_line == finding.line)
        for line in allowed
    )


def _in_changed_lines(
    finding: Finding, line_ranges: dict[str, set[int] | None], span_cache: dict[str, list[FunctionSpan]]
) -> bool:
    if finding.kind is FindingKind.VERIFICATION:
        return True
    if finding.path not in line_ranges:
        return False
    allowed = line_ranges[finding.path]
    if allowed is None or finding.line in allowed or finding.check_id in WHOLE_FILE_DIFF_CHECKS:
        return True
    if finding.check_id in FUNCTION_ANCHORED_CHECKS:
        spans = span_cache.get(finding.path)
        if spans is None:
            spans = _function_spans(finding.path)
            span_cache[finding.path] = spans
        return _touches_function(finding, allowed, spans)
    return False


def filter_by_diff_lines(report: Report, line_ranges: dict[str, set[int] | None] | None) -> Report:
    if line_ranges is None:
        return report
    span_cache: dict[str, list[FunctionSpan]] = {}
    kept = [finding for finding in report.findings if _in_changed_lines(finding, line_ranges, span_cache)]
    return replace(report, findings=kept)
