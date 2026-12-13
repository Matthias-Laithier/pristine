import argparse
from collections.abc import Callable, Sequence
lazy from concurrent.futures import Future, ThreadPoolExecutor
lazy from contextlib import nullcontext
lazy from contextvars import copy_context
lazy from pathlib import Path

from pristine.catalog.check_listing import matches_selector
lazy from pristine.checks.composition.edited_migrations import CHECK as EDITED_MIGRATIONS
lazy from pristine.checks.core.readability.function_clones.scripts import clone_outcomes_session
lazy from pristine.checks.definitions import PathCheck
lazy from pristine.imports.repository import graph as repository_graph
lazy from pristine.imports.repository import session as repository_session
lazy from pristine.reports.findings import Finding, FindingKind, Severity
lazy from pristine.reports.outcomes import Outcome
lazy from pristine.reports.triage import DependencyEdge
lazy from pristine.services.isolated_inspection import WORKER_COMMAND, worker_outcomes
lazy from pristine.services.outcome_cache import opening as cache_opening
lazy from pristine.services.outcome_cache import path_cache

MAX_PATH_CHECK_WORKERS = 4
GRAPH_CONTEXT_CHECKS = frozenset({"TEST-9", "DEP-3", "DEP-6", "DEP-7", "DEP-8", "DEP-12", "DEP-14"})


def cache_session(
    arguments: argparse.Namespace, cache_dir: str | None = None, grammar_cache_dir: str | None = None
) -> cache_opening.CacheSession | None:
    if arguments.no_cache:
        return None
    locs = cache_opening.cache_locations(arguments.paths or [Path(".")], cache_dir)
    return None if locs is None else cache_opening.open_cache_session(locs, grammar_cache_dir)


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
    checks: Sequence[PathCheck],
    files: list[str],
    work: Callable[[], dict[str, Outcome]],
    graph_files: list[str] | None = None,
) -> tuple[dict[str, Outcome], list[Finding]]:
    if not checks:
        return work(), []
    changed_set = set(files) if graph_files is not None else None
    contexts = [(check, copy_context()) for check in checks]
    runners = [
        (
            check,
            lambda fn=check.run, ctx=ctx, targets=(graph_files if graph_files is not None and check.check_id in GRAPH_CONTEXT_CHECKS else files): (
                ctx.run(fn, targets)
            ),
        )
        for check, ctx in contexts
    ]
    with ThreadPoolExecutor(max_workers=min(len(checks), MAX_PATH_CHECK_WORKERS)) as executor:
        outcomes = work()
        findings = _collect_path_findings([(check, executor.submit(runner)) for check, runner in runners])
    if changed_set is not None:
        findings = [
            f
            for f in findings
            if f.kind is FindingKind.VERIFICATION or f.check_id not in GRAPH_CONTEXT_CHECKS or f.path in changed_set
        ]
    return outcomes, findings


def _run_workers(
    files: list[str],
    jobs: int,
    session: cache_opening.CacheSession | None,
    checks: Sequence[PathCheck],
    graph_files: list[str] | None = None,
) -> tuple[dict[str, Outcome], list[Finding]]:
    if checks and all(check.check_id == EDITED_MIGRATIONS.check_id for check in checks):
        return _run_with_path_checks(checks, files, lambda: _run_workers(files, jobs, session, ())[0], graph_files)
    cache = None if session is None else session.open_store(WORKER_COMMAND)
    reused, unchecked = (dict[str, Outcome](), files) if cache is None else cache.lookup(files)
    if not unchecked:
        if cache is not None:
            cache.save()
        return _run_with_path_checks(checks, files, lambda: reused, graph_files)
    clones = (
        clone_outcomes_session() if any(check.check_id in {"STR-10", "STR-22"} for check in checks) else nullcontext()
    )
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

        return _run_with_path_checks(checks, files, collect, graph_files)


def execute_checks(
    files: list[str],
    jobs: int,
    arguments: argparse.Namespace,
    session: cache_opening.CacheSession | None,
    checks: Sequence[PathCheck] | Callable[[], Sequence[PathCheck]],
    *,
    cacheable: bool,
    graph_files: list[str] | None = None,
) -> tuple[dict[str, Outcome], list[Finding], Sequence[DependencyEdge] | None]:
    only, need_edges = getattr(arguments, "only", []), getattr(arguments, "triage", "density") == "topo"
    selected = lambda check_id: not only or any(matches_selector(check_id, s) for s in only)
    with repository_session.import_graph_session():
        outcomes, path_findings = path_cache.run_cached_path_checks(
            checks,
            files,
            session,
            lambda live: _run_workers(files, jobs, session, live, graph_files),
            enabled=cacheable and graph_files is None,
            selected=selected,
            load_live=lambda: (EDITED_MIGRATIONS,),
        )
        edges = repository_graph.repository_import_graph(graph_files or files)[1] if need_edges else None
    return outcomes, path_findings, edges
