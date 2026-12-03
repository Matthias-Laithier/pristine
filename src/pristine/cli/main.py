import argparse
import os
import sys
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor
from dataclasses import replace
from pathlib import Path

from pristine.cli.arguments import parser
lazy from pristine.audit.osv_json import parse_osv_json
lazy from pristine.catalog.check_listing import matches_selector, render_checks_json, render_checks_text, select_entries
lazy from pristine.catalog.guide import GUIDE
lazy from pristine.checks.registry import path_checks
lazy from pristine.cli.architecture import run_impact, run_init, run_map
lazy from pristine.cli.audit import render_json as render_audit_json
lazy from pristine.cli.audit import render_text as render_audit_text
lazy from pristine.cli.filters import contract_excludes, filter_by_diff_lines, filter_by_selectors, validate_selectors
lazy from pristine.cli.rendering import render_json, render_text
lazy from pristine.engine.grammar_downloads import grammar_download_notices
lazy from pristine.files.discovery import discover_changed_files, discover_changed_lines, discover_files, missing_paths
lazy from pristine.imports.repository import import_graph_session
lazy from pristine.project.inspection import inspect_project
lazy from pristine.reports.findings import Finding, Severity
lazy from pristine.reports.outcomes import Outcome
lazy from pristine.reports.report import Report, build_report
lazy from pristine.services import osv_scanner
lazy from pristine.services.isolated_inspection import WORKER_COMMAND, default_jobs, worker_outcomes
lazy from pristine.services.outcome_cache import cache_locations, open_outcome_cache

CACHE_DIRECTORY_SETTING = "PRISTINE_CACHE_DIR"
EXIT_CLEAN = 0
EXIT_ERRORS_FOUND = 1
EXIT_USAGE = 2
EXIT_INCOMPLETE_VERIFICATION = 3

type CommandHandler = Callable[[argparse.Namespace], int]


def print_report(report: Report, arguments: argparse.Namespace) -> int:
    filtered = filter_by_selectors(report, getattr(arguments, "only", []))
    context = bool(getattr(arguments, "context", False))
    rendered = (
        render_json(filtered, arguments.max, context=context)
        if arguments.json
        else render_text(filtered, arguments.max, context=context)
    )
    print(rendered)
    return report_exit_code(filtered, fail_on_warning=bool(getattr(arguments, "fail_on_warning", False)))


def report_exit_code(report: Report, *, fail_on_warning: bool = False) -> int:
    if report.verification_failed:
        return EXIT_INCOMPLETE_VERIFICATION
    has_failure = report.count(Severity.ERROR) or (fail_on_warning and report.count(Severity.WARNING))
    return EXIT_ERRORS_FOUND if has_failure else EXIT_CLEAN


def file_outcomes(files: list[str], jobs: int, arguments: argparse.Namespace) -> dict[str, Outcome]:
    roots = arguments.paths or [Path(".")]
    locations = None if arguments.no_cache else cache_locations(roots, os.environ.get(CACHE_DIRECTORY_SETTING))
    cache = None if locations is None else open_outcome_cache(locations, WORKER_COMMAND)
    if cache is None:
        with worker_outcomes(files, jobs) as completed:
            return dict(completed)
    reused, unchecked = cache.lookup(files)
    with worker_outcomes(unchecked, jobs) as completed:
        return reused | dict(cache.recorded(completed))


def target_files(arguments: argparse.Namespace, excludes: list[str]) -> list[str] | None:
    if arguments.changed or arguments.diff is not None:
        return discover_changed_files(arguments.paths, excludes, arguments.diff)
    return discover_files(arguments.paths, excludes)


def _validate_check_args(arguments: argparse.Namespace) -> int | None:
    if arguments.diff_lines and not arguments.changed and arguments.diff is None:
        print("pristine: --diff-lines requires --changed or --diff REF", file=sys.stderr)
        return EXIT_USAGE
    if not arguments.paths and not arguments.changed and arguments.diff is None:
        print("pristine: provide at least one path, or pass --changed or --diff REF", file=sys.stderr)
        return EXIT_USAGE
    return None if validate_selectors(arguments.only) else EXIT_USAGE


def _run_path_and_file_checks(
    files: list[str], jobs: int, arguments: argparse.Namespace
) -> tuple[dict[str, Outcome], list[Finding]]:
    checks = [
        check
        for check in path_checks()
        if not arguments.only or any(matches_selector(check.check_id, selector) for selector in arguments.only)
    ]
    if not checks:
        return file_outcomes(files, jobs, arguments), []
    with import_graph_session(), ThreadPoolExecutor(max_workers=len(checks)) as executor:
        pending = [executor.submit(check.run, files) for check in checks]
        outcomes = file_outcomes(files, jobs, arguments)
        return outcomes, [finding for future in pending for finding in future.result()]


def run_check(arguments: argparse.Namespace) -> int:
    if (error_code := _validate_check_args(arguments)) is not None:
        return error_code
    extra_excludes, contract_error = contract_excludes(arguments.paths)
    if contract_error is not None:
        return print_report(contract_error, arguments)
    files = target_files(arguments, [*extra_excludes, *arguments.exclude])
    line_ranges = discover_changed_lines(arguments.paths, arguments.diff) if arguments.diff_lines else None
    if files is None or (arguments.diff_lines and line_ranges is None):
        scope = f"--diff {arguments.diff}" if arguments.diff is not None else "--changed"
        return print_report(Report([], {".": f"could not resolve git changes for {scope}"}, {}, 0, ()), arguments)
    jobs = arguments.jobs if arguments.jobs is not None else default_jobs()
    for notice in grammar_download_notices(files):
        print(notice, file=sys.stderr)
    outcomes, path_findings = _run_path_and_file_checks(files, jobs, arguments)
    report = build_report(outcomes, path_findings, missing_paths(arguments.paths))
    return print_report(filter_by_diff_lines(report, line_ranges), arguments)


def run_project(arguments: argparse.Namespace) -> int:
    if not validate_selectors(arguments.only):
        return EXIT_USAGE
    if not arguments.path.is_dir():
        print(f"pristine: not a directory: {arguments.path}", file=sys.stderr)
        return EXIT_USAGE
    return print_report(inspect_project(arguments.path), arguments)


def run_audit(arguments: argparse.Namespace) -> int:
    result = osv_scanner.scan_lockfile(arguments.path)
    report = parse_osv_json(result.stdout, (result.problem,) if result.problem is not None else ())
    target_matches = (
        result.target_path is not None
        and len(report.sources) == 1
        and report.sources[0].path == result.target_path
        and report.sources[0].source_type == "lockfile"
    )
    if not target_matches and (result.target_path is not None or result.problem is None):
        report = replace(
            report, problems=(*report.problems, "native source evidence does not match the requested lockfile")
        )
    if result.problem is None and result.extracted_packages != report.counts["packages"]:
        report = replace(
            report, problems=(*report.problems, "native extraction count contradicts its package evidence")
        )
    if (result.returncode == EXIT_CLEAN and report.findings) or (
        result.returncode == EXIT_ERRORS_FOUND and not report.findings
    ):
        report = replace(
            report, problems=(*report.problems, "OSV-Scanner exit status contradicts its advisory findings")
        )
    print(render_audit_json(report, arguments.max) if arguments.json else render_audit_text(report, arguments.max))
    if report.verification_failed:
        return EXIT_INCOMPLETE_VERIFICATION
    return EXIT_ERRORS_FOUND if report.findings else EXIT_CLEAN


def run_checks(arguments: argparse.Namespace) -> int:
    entries, unknown = select_entries(arguments.filters)
    if unknown:
        print(f"pristine: unknown check selector: {', '.join(unknown)}", file=sys.stderr)
        return EXIT_USAGE
    print(render_checks_json(entries) if arguments.json else render_checks_text(entries))
    return EXIT_CLEAN


def run_guide(_: argparse.Namespace) -> int:
    print(GUIDE, end="")
    return EXIT_CLEAN


def command_handlers() -> dict[str, CommandHandler]:
    return {
        "check": run_check,
        "project": run_project,
        "audit": run_audit,
        "impact": run_impact,
        "map": run_map,
        "init": run_init,
        "guide": run_guide,
        "checks": run_checks,
    }


def main(argv: list[str] | None = None) -> int:
    arguments = parser().parse_args(argv)
    return command_handlers()[arguments.command](arguments)
