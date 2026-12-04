import argparse
import json
import os
import sys
from collections.abc import Callable, Sequence
from concurrent.futures import ThreadPoolExecutor
from dataclasses import replace
from pathlib import Path

from pristine.cli.arguments import parser
lazy from pristine.audit.osv_json import parse_osv_json
lazy from pristine.catalog.check_listing import matches_selector, render_checks_json, render_checks_text, select_entries
lazy from pristine.catalog.guide import GUIDE
lazy from pristine.checks.definitions import PathCheck
lazy from pristine.checks.registry import path_checks
lazy from pristine.cli.architecture import run_impact, run_init, run_map
lazy from pristine.cli.audit import audit_evidence_problems
lazy from pristine.cli.audit import render_json as render_audit_json
lazy from pristine.cli.audit import render_text as render_audit_text
lazy from pristine.cli.baseline import build_baseline, write_baseline
lazy from pristine.cli.filters import (
    apply_baseline_file,
    contract_excludes,
    filter_by_diff_lines,
    filter_by_selectors,
    target_files,
    validate_check_args,
    validate_selectors,
)
lazy from pristine.cli.rendering import render_json, render_text
lazy from pristine.engine.grammar_downloads import grammar_download_notices
lazy from pristine.files.discovery import discover_changed_lines, discover_files, missing_paths
lazy from pristine.imports.repository import import_graph_session, repository_import_graph
lazy from pristine.project.inspection import inspect_project
lazy from pristine.reports.findings import Finding, Severity
lazy from pristine.reports.outcomes import Outcome
lazy from pristine.reports.report import Report, build_report
lazy from pristine.reports.triage import DependencyEdge
lazy from pristine.services import osv_scanner
lazy from pristine.services.isolated_inspection import WORKER_COMMAND, default_jobs, worker_outcomes
lazy from pristine.services.outcome_cache import cache_locations, open_outcome_cache

CACHE_DIRECTORY_SETTING = "PRISTINE_CACHE_DIR"
EXIT_CLEAN = 0
EXIT_ERRORS_FOUND = 1
EXIT_USAGE = 2
EXIT_INCOMPLETE_VERIFICATION = 3

type CommandHandler = Callable[[argparse.Namespace], int]


def print_report(
    report: Report, arguments: argparse.Namespace, *, edges: Sequence[DependencyEdge] | None = None
) -> int:
    filtered = filter_by_selectors(report, getattr(arguments, "only", []))
    context = bool(getattr(arguments, "context", False))
    triage = str(getattr(arguments, "triage", "density"))
    rendered = (
        render_json(filtered, arguments.max, context=context, triage_order=triage, edges=edges)
        if arguments.json
        else render_text(filtered, arguments.max, context=context, triage_order=triage, edges=edges)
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


def _execute_checks(
    files: list[str], jobs: int, arguments: argparse.Namespace
) -> tuple[dict[str, Outcome], list[Finding], Sequence[DependencyEdge] | None]:
    only = getattr(arguments, "only", [])
    checks = [check for check in path_checks() if not only or any(matches_selector(check.check_id, s) for s in only)]
    need_edges = getattr(arguments, "triage", "density") == "topo"
    with import_graph_session():
        outcomes, path_findings = _run_workers(files, jobs, arguments, checks)
        edges = repository_import_graph(files)[1] if need_edges else None
    return outcomes, path_findings, edges


def _run_workers(
    files: list[str], jobs: int, arguments: argparse.Namespace, checks: list[PathCheck]
) -> tuple[dict[str, Outcome], list[Finding]]:
    if not checks:
        return file_outcomes(files, jobs, arguments), []
    with ThreadPoolExecutor(max_workers=len(checks)) as executor:
        pending = [executor.submit(check.run, files) for check in checks]
        outcomes = file_outcomes(files, jobs, arguments)
        return outcomes, [finding for future in pending for finding in future.result()]


def run_check(arguments: argparse.Namespace) -> int:
    if (error_code := validate_check_args(arguments)) is not None:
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
    outcomes, path_findings, edges = _execute_checks(files, jobs, arguments)
    report = build_report(outcomes, path_findings, missing_paths(arguments.paths))
    final = apply_baseline_file(
        filter_by_diff_lines(report, line_ranges), arguments.baseline, prune=arguments.prune_baseline
    )
    return print_report(final, arguments, edges=edges)


def run_baseline(arguments: argparse.Namespace) -> int:
    extra_excludes, contract_error = contract_excludes(arguments.paths)
    if contract_error is not None:
        print(next(iter(contract_error.unchecked.values())), file=sys.stderr)
        return EXIT_INCOMPLETE_VERIFICATION
    files = discover_files(arguments.paths, [*extra_excludes, *arguments.exclude])
    outcomes, path_findings, _ = _execute_checks(files, arguments.jobs or default_jobs(), arguments)
    report = build_report(outcomes, path_findings, missing_paths(arguments.paths))
    write_baseline(report, arguments.write) if arguments.write is not None else print(
        json.dumps(build_baseline(report), indent=2)
    )
    return EXIT_CLEAN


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
    report = replace(report, problems=audit_evidence_problems(result, report))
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
        "baseline": run_baseline,
        "guide": run_guide,
        "checks": run_checks,
    }


def main(argv: list[str] | None = None) -> int:
    arguments = parser().parse_args(argv)
    return command_handlers()[arguments.command](arguments)
