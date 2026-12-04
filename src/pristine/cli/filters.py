import argparse
import sys
from dataclasses import replace
from pathlib import Path

from pristine.catalog.check_listing import matches_selector, select_entries
from pristine.cli.baseline import apply_baseline, load_baseline, prune_baseline
from pristine.contract import ContractError, load_contract
from pristine.files.discovery import discover_changed_files, discover_files
from pristine.reports.findings import Finding, FindingKind
from pristine.reports.report import Report
from pristine.services.grammars import GrammarError, language_for
from pristine.syntax.parsing import FunctionSpan, parse_file

EXIT_USAGE = 2
WHOLE_FILE_DIFF_CHECKS = frozenset(
    {"STR-1", "STR-7", "STR-9", "STR-12", "STR-15", "STR-19", "DEP-6", "DEP-9", "DEP-12", "SAFE-12", "TEST-9"}
)
FUNCTION_ANCHORED_CHECKS = frozenset({"STR-2", "STR-3", "TEST-7"})


def target_files(arguments: argparse.Namespace, excludes: list[str]) -> list[str] | None:
    if arguments.changed or arguments.diff is not None:
        return discover_changed_files(arguments.paths, excludes, arguments.diff)
    return discover_files(arguments.paths, excludes)


def validate_check_args(arguments: argparse.Namespace) -> int | None:
    if arguments.diff_lines and not arguments.changed and arguments.diff is None:
        sys.stderr.write("pristine: --diff-lines requires --changed or --diff REF\n")
        return EXIT_USAGE
    if arguments.prune_baseline and arguments.baseline is None:
        sys.stderr.write("pristine: --prune-baseline requires --baseline FILE\n")
        return EXIT_USAGE
    if not arguments.paths and not arguments.changed and arguments.diff is None:
        sys.stderr.write("pristine: provide at least one path, or pass --changed or --diff REF\n")
        return EXIT_USAGE
    return None if validate_selectors(arguments.only) else EXIT_USAGE


def _cwd_excludes(patterns: tuple[str, ...], root_dir: str | None) -> list[str]:
    if root_dir is None or not patterns:
        return list(patterns)
    cwd = Path.cwd().resolve().as_posix()
    prefix = "" if cwd == root_dir or not cwd.startswith(f"{root_dir}/") else cwd.removeprefix(f"{root_dir}/") + "/"
    if not prefix:
        return list(patterns)
    adjusted = [pattern.removeprefix(prefix) for pattern in patterns if pattern.startswith(prefix)]
    return [*patterns, *adjusted]


def contract_excludes(paths: list[Path]) -> tuple[list[str], Report | None]:
    anchor = next((path for path in paths if path.exists()), Path("."))
    try:
        contract = load_contract(anchor)
    except ContractError as error:
        return [], Report([], {error.path: error.message}, {}, 0, ())
    return _cwd_excludes(contract.exclude, contract.root_dir), None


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
    matched = next((span for span in spans if span.start_line == finding.line), None)
    return matched is not None and any(matched.start_line <= line <= matched.end_line for line in allowed)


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
        return _touches_function(finding, allowed, span_cache.get(finding.path, []))
    return False


def filter_by_diff_lines(report: Report, line_ranges: dict[str, set[int] | None] | None) -> Report:
    if line_ranges is None:
        return report
    needed = {finding.path for finding in report.findings if finding.check_id in FUNCTION_ANCHORED_CHECKS}
    span_cache = {path: _function_spans(path) for path in needed}
    kept = [finding for finding in report.findings if _in_changed_lines(finding, line_ranges, span_cache)]
    return replace(report, findings=kept)


def apply_baseline_file(report: Report, baseline_path: Path | None, *, prune: bool = False) -> Report:
    if baseline_path is None:
        return report
    baseline, error = load_baseline(baseline_path)
    if error is not None or baseline is None:
        return Report([], {baseline_path.as_posix(): error or "could not load baseline"}, {}, 0, ())
    if prune:
        prune_baseline(report, baseline, baseline_path)
    filtered, _ = apply_baseline(report, baseline)
    return filtered
