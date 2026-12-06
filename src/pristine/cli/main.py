import argparse
import os
import sys
from collections.abc import Callable, Sequence
lazy from concurrent.futures import Future, ThreadPoolExecutor
lazy from contextlib import ExitStack, nullcontext
lazy from contextvars import copy_context
lazy from dataclasses import replace
lazy from pathlib import Path

from pristine.cli.arguments import parser
lazy from pristine.audit.osv_json import parse_osv_json
lazy from pristine.catalog.check_listing import matches_selector, render_checks_json, render_checks_text, select_entries
lazy from pristine.catalog.guide import GUIDE
lazy from pristine.checks import registry as check_registry
lazy from pristine.checks.composition.edited_migrations import CHECK as EDITED_MIGRATIONS
lazy from pristine.checks.core.readability.function_clones import clone_outcomes_session
lazy from pristine.checks.definitions import PathCheck
lazy from pristine.checks.registry import path_checks
lazy from pristine.cli import architecture, filters
lazy from pristine.cli import audit as audit_cli
lazy from pristine.cli.rendering import render_json, render_text
lazy from pristine.engine.grammar_downloads import grammar_download_notices
lazy from pristine.files.discovery import discover_changed_lines, missing_paths
lazy from pristine.files.paths import fresh_file_stats
lazy from pristine.imports.repository import import_graph_session, repository_import_graph
lazy from pristine.project.inspection import inspect_project
lazy from pristine.reports.findings import Finding, FindingKind, Severity
lazy from pristine.reports.outcomes import Outcome
lazy from pristine.reports.report import Report, build_report
lazy from pristine.reports.triage import DependencyEdge
lazy from pristine.services import osv_scanner, outcome_cache
lazy from pristine.services.git import cache_ls_files
lazy from pristine.services.grammars import use_known_grammar_dir
lazy from pristine.services.isolated_inspection import WORKER_COMMAND, default_jobs, worker_outcomes

CACHE_DIRECTORY_SETTING, GRAMMAR_CACHE_SETTING = "PRISTINE_CACHE_DIR", "TSLP_CACHE_DIR"
EXIT_CLEAN, EXIT_ERRORS_FOUND, EXIT_USAGE, EXIT_INCOMPLETE_VERIFICATION, MAX_PATH_CHECK_WORKERS = 0, 1, 2, 3, 4


def exit_code(*, verification_failed: bool, has_errors: bool) -> int:
    return EXIT_INCOMPLETE_VERIFICATION if verification_failed else (EXIT_ERRORS_FOUND if has_errors else EXIT_CLEAN)


def print_report(
    report: Report, arguments: argparse.Namespace, *, edges: Sequence[DependencyEdge] | None = None
) -> int:
    filtered = filters.filter_by_selectors(report, getattr(arguments, "only", []))
    ctx, triage = bool(getattr(arguments, "context", False)), str(getattr(arguments, "triage", "density"))
    render = render_json if arguments.json else render_text
    print(render(filtered, arguments.max, context=ctx, triage_order=triage, edges=edges))
    fail_warn = bool(getattr(arguments, "fail_on_warning", False))
    has_err = bool(filtered.count(Severity.ERROR)) or (fail_warn and bool(filtered.count(Severity.WARNING)))
    return exit_code(verification_failed=filtered.verification_failed, has_errors=has_err)


def _cache_session(arguments: argparse.Namespace) -> outcome_cache.CacheSession | None:
    if arguments.no_cache:
        return None
    locs = outcome_cache.cache_locations(arguments.paths or [Path(".")], os.environ.get(CACHE_DIRECTORY_SETTING))
    return None if locs is None else outcome_cache.open_cache_session(locs, os.environ.get(GRAMMAR_CACHE_SETTING))


def _collect_path_findings(pending: list[tuple[PathCheck, Future[list[Finding]]]]) -> list[Finding]:
    findings: list[Finding] = []
    for check, future in pending:
        if (error := future.exception()) is None:
            findings.extend(future.result())
            continue
        if not isinstance(error, Exception):
            raise error
        message = f"path check {check.check_id} failed ({type(error).__name__}: {error})"
        findings.append(Finding(".", 1, check.check_id, Severity.WARNING, message, FindingKind.VERIFICATION))
    return findings


def _run_with_path_checks(
    checks: Sequence[PathCheck], files: list[str], work: Callable[[], dict[str, Outcome]]
) -> tuple[dict[str, Outcome], list[Finding]]:
    if not checks:
        return work(), []
    contexts = [(check, copy_context()) for check in checks]
    runners = [(check, lambda fn=check.run, ctx=ctx: ctx.run(fn, files)) for check, ctx in contexts]
    with ThreadPoolExecutor(max_workers=min(len(checks), MAX_PATH_CHECK_WORKERS)) as executor:
        return work(), _collect_path_findings([(check, executor.submit(runner)) for check, runner in runners])


def _run_workers(
    files: list[str], jobs: int, session: outcome_cache.CacheSession | None, checks: Sequence[PathCheck]
) -> tuple[dict[str, Outcome], list[Finding]]:
    if checks and all(check.check_id == EDITED_MIGRATIONS.check_id for check in checks):
        return _run_with_path_checks(checks, files, lambda: _run_workers(files, jobs, session, ())[0])
    cache = None if session is None else session.open_store(WORKER_COMMAND)
    reused, unchecked = (dict[str, Outcome](), files) if cache is None else cache.lookup(files)
    if not unchecked:
        if cache is not None:
            cache.save()
        return _run_with_path_checks(checks, files, lambda: reused)
    clones = clone_outcomes_session() if any(check.check_id == "STR-10" for check in checks) else nullcontext()
    with clones as publish, worker_outcomes(unchecked, jobs) as completed:

        def collect() -> dict[str, Outcome]:
            fresh: dict[str, Outcome] = {}
            try:
                fresh = dict(completed if cache is None else cache.recorded(completed))
                reused.update(fresh)
                return reused
            finally:
                if publish is not None:
                    publish(fresh)

        return _run_with_path_checks(checks, files, collect)


def _execute_checks(
    files: list[str], jobs: int, arguments: argparse.Namespace, session: outcome_cache.CacheSession | None
) -> tuple[dict[str, Outcome], list[Finding], Sequence[DependencyEdge] | None]:
    only, need_edges = getattr(arguments, "only", []), getattr(arguments, "triage", "density") == "topo"
    selected = lambda check_id: not only or any(matches_selector(check_id, s) for s in only)
    with import_graph_session():
        outcomes, path_findings = outcome_cache.run_cached_path_checks(
            path_checks,
            files,
            session,
            lambda live: _run_workers(files, jobs, session, live),
            enabled=not need_edges and path_checks is check_registry.path_checks,
            selected=selected,
            load_live=lambda: (EDITED_MIGRATIONS,),
        )
        edges = repository_import_graph(files)[1] if need_edges else None
    return outcomes, path_findings, edges


def run_check(arguments: argparse.Namespace) -> int:
    known = arguments.only and outcome_cache.known_path_selectors(arguments.only, matches_selector)
    validation = argparse.Namespace(**(vars(arguments) | {"only": []})) if known else arguments
    if (error_code := filters.validate_check_args(validation)) is not None:
        return error_code
    extra_excludes, contract_error = filters.contract_excludes(arguments.paths)
    if contract_error is not None:
        return print_report(contract_error, arguments)
    session = _cache_session(arguments)
    use_path = getattr(arguments, "triage", "density") != "topo" and path_checks is check_registry.path_checks
    with fresh_file_stats(), ExitStack() as stack:
        stack.enter_context(cache_ls_files())
        stack.enter_context(outcome_cache.active_cache_session(session))
        stack.enter_context(use_known_grammar_dir(None if session is None else session.grammars))
        only = arguments.only if use_path else None
        finish = stack.enter_context(outcome_cache.preload_cache(session, WORKER_COMMAND, only, matches_selector))
        files = filters.target_files(arguments, [*extra_excludes, *arguments.exclude])
        finish()
        line_ranges = discover_changed_lines(arguments.paths, arguments.diff) if arguments.diff_lines else None
        if files is None or (arguments.diff_lines and line_ranges is None):
            scope = f"--diff {arguments.diff}" if arguments.diff is not None else "--changed"
            return print_report(Report([], {".": f"could not resolve git changes for {scope}"}, {}, 0, ()), arguments)
        for notice in grammar_download_notices(files):
            print(notice, file=sys.stderr)
        outcomes, path_findings, edges = _execute_checks(files, arguments.jobs or default_jobs(), arguments, session)
    report = build_report(outcomes, path_findings, missing_paths(arguments.paths))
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
        arch = {"impact": architecture.run_impact, "map": architecture.run_map, "init": architecture.run_init}
        return arch[args.command](args)
    cmds = {"check": run_check, "project": run_project, "audit": run_audit, "guide": run_guide, "checks": run_checks}
    return cmds[args.command](args)
