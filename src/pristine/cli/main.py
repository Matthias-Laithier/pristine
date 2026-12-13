import argparse
import os
import sys
from collections.abc import Sequence
lazy from contextlib import ExitStack
lazy from dataclasses import replace

from pristine.cli.arguments import parser
lazy from pristine.audit.osv_json import parse_osv_json
lazy from pristine.catalog.check_listing import matches_selector, render_checks_json, render_checks_text, select_entries
lazy from pristine.catalog.guide import GUIDE
lazy from pristine.checks import registry as check_registry
lazy from pristine.checks.registry import path_checks
lazy from pristine.cli import audit as audit_cli
lazy from pristine.cli import filters
lazy from pristine.cli.architecture import atlas, impact, init_contract
lazy from pristine.cli.check_runner import cache_session, execute_checks
lazy from pristine.cli.rendering import render_json, render_text
lazy from pristine.engine.grammar_downloads import grammar_download_notices
lazy from pristine.files.discovery import discover_changed_lines, missing_paths
lazy from pristine.files.paths import fresh_file_stats
lazy from pristine.project.inspection import inspect_project
lazy from pristine.reports import report as report_models
lazy from pristine.reports.findings import Severity
lazy from pristine.reports.triage import DependencyEdge
lazy from pristine.services import osv_scanner
lazy from pristine.services.git import cache_ls_files
lazy from pristine.services.grammars import use_known_grammar_dir
lazy from pristine.services.isolated_inspection import WORKER_COMMAND, default_jobs
lazy from pristine.services.outcome_cache import opening as cache_opening
lazy from pristine.services.outcome_cache import path_cache

EXIT_CLEAN, EXIT_ERRORS_FOUND, EXIT_USAGE, EXIT_INCOMPLETE_VERIFICATION = 0, 1, 2, 3


def exit_code(*, verification_failed: bool, has_errors: bool) -> int:
    return EXIT_INCOMPLETE_VERIFICATION if verification_failed else (EXIT_ERRORS_FOUND if has_errors else EXIT_CLEAN)


def print_report(
    report: report_models.Report, arguments: argparse.Namespace, *, edges: Sequence[DependencyEdge] | None = None
) -> int:
    filtered = filters.filter_by_selectors(report, getattr(arguments, "only", []))
    ctx, triage = bool(getattr(arguments, "context", False)), str(getattr(arguments, "triage", "density"))
    render = render_json if arguments.json else render_text
    print(render(filtered, arguments.max, context=ctx, triage_order=triage, edges=edges))
    fail_warn = bool(getattr(arguments, "fail_on_warning", False))
    has_err = bool(filtered.count(Severity.ERROR)) or (fail_warn and bool(filtered.count(Severity.WARNING)))
    return exit_code(verification_failed=filtered.verification_failed, has_errors=has_err)


def _scope_error(diff: str | None) -> report_models.Report:
    scope = f"--diff {diff}" if diff is not None else "--changed"
    return report_models.Report([], {".": f"could not resolve git changes for {scope}"}, {}, 0, ())


def _open_check_session(arguments: argparse.Namespace) -> cache_opening.CacheSession | None:
    cache_dir = os.environ.get("PRISTINE_CACHE_DIR")
    grammar_cache_dir = os.environ.get("TREE_SITTER_LANGUAGE_PACK_CACHE_DIR") or os.environ.get("TSLP_CACHE_DIR")
    return cache_session(arguments, cache_dir, grammar_cache_dir)


def _enter_check_context(
    stack: ExitStack, session: cache_opening.CacheSession | None, arguments: argparse.Namespace, *, use_path: bool
) -> object:
    stack.enter_context(cache_ls_files())
    stack.enter_context(cache_opening.active_cache_session(session))
    stack.enter_context(use_known_grammar_dir(None if session is None else session.grammars))
    only = arguments.only if use_path else None
    return stack.enter_context(path_cache.preload_cache(session, WORKER_COMMAND, only, matches_selector))


def _validate_check_request(arguments: argparse.Namespace) -> tuple[int | None, list[str]]:
    known = arguments.only and path_cache.known_path_selectors(arguments.only, matches_selector)
    validation = argparse.Namespace(**(vars(arguments) | {"only": []})) if known else arguments
    if (error_code := filters.validate_check_args(validation)) is not None:
        return error_code, []
    extra_excludes, contract_error = filters.contract_excludes(arguments.paths)
    if contract_error is not None:
        return print_report(contract_error, arguments), []
    return None, [*extra_excludes, *arguments.exclude]


def run_check(arguments: argparse.Namespace) -> int:
    error_code, all_excludes = _validate_check_request(arguments)
    if error_code is not None:
        return error_code
    session = _open_check_session(arguments)
    use_path = getattr(arguments, "triage", "density") != "topo" and path_checks is check_registry.path_checks
    with fresh_file_stats(), ExitStack() as stack:
        finish = _enter_check_context(stack, session, arguments, use_path=use_path)
        files = filters.target_files(arguments, all_excludes)
        if callable(finish):
            finish()
        line_ranges = discover_changed_lines(arguments.paths, arguments.diff) if arguments.diff_lines else None
        if files is None or (arguments.diff_lines and line_ranges is None):
            return print_report(_scope_error(arguments.diff), arguments)
        graph_files = filters.graph_context_files(arguments, all_excludes) if files else None
        for notice in grammar_download_notices(files):
            print(notice, file=sys.stderr)
        outcomes, path_findings, edges = execute_checks(
            files,
            arguments.jobs or default_jobs(),
            arguments,
            session,
            path_checks,
            cacheable=use_path,
            graph_files=graph_files,
        )
    report = report_models.build_report(outcomes, path_findings, missing_paths(arguments.paths))
    return print_report(filters.filter_by_diff_lines(report, line_ranges), arguments, edges=edges)


def run_project(arguments: argparse.Namespace) -> int:
    if not filters.validate_selectors(arguments.only):
        return EXIT_USAGE
    if not arguments.path.is_dir():
        print(f"pristine: not a directory: {arguments.path}", file=sys.stderr)
        return EXIT_USAGE
    return print_report(inspect_project(arguments.path), arguments)


def run_audit(arguments: argparse.Namespace) -> int:
    result = osv_scanner.scan_lockfile(arguments.path)
    report = parse_osv_json(result.stdout, (result.problem,) if result.problem is not None else ())
    report = replace(report, problems=audit_cli.audit_evidence_problems(result, report))
    print((audit_cli.render_json if arguments.json else audit_cli.render_text)(report, arguments.max))
    return exit_code(verification_failed=report.verification_failed, has_errors=bool(report.findings))


def run_checks(arguments: argparse.Namespace) -> int:
    entries, unknown = select_entries(arguments.filters)
    if unknown:
        print(f"pristine: unknown check selector: {', '.join(unknown)}", file=sys.stderr)
        return EXIT_USAGE
    print((render_checks_json if arguments.json else render_checks_text)(entries))
    return EXIT_CLEAN


def run_guide(_: argparse.Namespace) -> int:
    print(GUIDE, end="")
    return EXIT_CLEAN


def main(argv: list[str] | None = None) -> int:
    args = parser().parse_args(argv)
    if args.command in {"impact", "map", "init"}:
        arch = {"impact": impact.run_impact, "map": atlas.run_map, "init": init_contract.run_init}
        return arch[args.command](args)
    cmds = {"check": run_check, "project": run_project, "audit": run_audit, "guide": run_guide, "checks": run_checks}
    return cmds[args.command](args)
