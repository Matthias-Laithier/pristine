from collections import defaultdict
from collections.abc import Iterator

from pristine.checks.composition.architecture.singleton_resources.file_facts import (
    Facts,
    extract,
    file_facts,
    is_eligible,
    may_call,
)
from pristine.checks.composition.architecture.singleton_resources.script_facts import (
    SCRIPT_SUFFIXES,
    script_singleton_sites,
)
from pristine.checks.definitions import PathCheck
from pristine.imports.edges import SourceFile
from pristine.imports.repository.graph import repository_import_graph
from pristine.imports.repository.roots import nearest_manifest_root
from pristine.imports.repository.session import session_file_stats
from pristine.reports.findings import Finding, Severity
from pristine.reports.outcomes import Checked, Outcome, pending_worker_outcomes
lazy from pristine.imports import import_cache

CHECK_ID, CACHE_NAME = "DEP-10", "singleton-resources-v1"
SUMMARY = (
    "Detects heavyweight singleton resources (database engines/pools, Prisma/Redis/Supabase/QueryClient/HTTP client "
    "pools, AI/vector/cloud SDK clients, and Python pydantic-settings BaseSettings subclasses) constructed in more "
    "than one non-test Python or JS/TS module. Tests, migrations, alembic, scripts, and __main__.py are exempt."
)

type _Sites = dict[tuple[str, tuple[str, bool]], dict[str, int]]


def _settings(rows: list[tuple[str, str]]) -> tuple[set[str], set[tuple[str, str]]]:
    known: set[tuple[str, str]] = {(p, row[2:]) for p, row in rows if row.startswith("D:")}
    edges: list[tuple[str, str, str, str]] = [
        (p, row[0], name, base) for p, row in rows if row[0] != "D" for name, base in (row[2:].split(":", 1),)
    ]
    while True:
        names: set[str] = {name for _, name in known}
        added: set[tuple[str, str]] = {
            (p, name) for p, kind, name, base in edges if ((p, base) in known if kind == "L" else base in names)
        }
        if added <= known:
            return names, known
        known.update(added)


def _eligible_sources(
    sources: dict[str, SourceFile], workers: dict[str, Outcome]
) -> Iterator[tuple[SourceFile, Checked | None]]:
    for path, source in sources.items():
        if path.endswith(".py") and is_eligible(path):
            outcome = workers.get(path)
            yield source, outcome if isinstance(outcome, Checked) else None


def _collect(sources: dict[str, SourceFile]) -> dict[str, Facts]:
    eligible = _eligible_sources(sources, pending_worker_outcomes() or {})
    if (cache := import_cache.ImportCache.open(CACHE_NAME)) is None:
        return _collect_uncached(eligible)
    stats = session_file_stats()
    result = {source.path: facts for source, worker in eligible if (facts := file_facts(source, cache, stats, worker))}
    cache.save()
    return result


def _collect_uncached(sources: Iterator[tuple[SourceFile, Checked | None]]) -> dict[str, Facts]:
    facts: dict[str, Facts] = {}
    fallback: list[SourceFile] = []
    for src, outcome in sources:
        if outcome is not None and outcome.singleton_facts is not None:
            facts[src.path] = outcome.singleton_facts
            continue
        fallback.append(src)
        if "class " in src.text:
            facts[src.path] = extract(src.path, src.text, classes_only=True)
    names, _ = _settings([(p, row) for p, rows in facts.items() for row, flag in rows if flag == 0])
    facts.update((src.path, extract(src.path, src.text)) for src in fallback if may_call(src.text, names))
    return {path: rows for path, rows in facts.items() if rows}


def _sites(facts: dict[str, Facts]) -> _Sites:
    names, known = _settings([(p, row) for p, items in facts.items() for row, flag in items if flag == 0])
    sites: _Sites = defaultdict(dict)
    for path, items in facts.items():
        calls = [(item, False, ln) for item, ln in items if ln > 0]
        packed = items[-1][0] if items[-1][1] == -1 else ""
        if packed:
            calls.extend(_settings_calls(path, packed, names, known))
        if not calls:
            continue
        root = nearest_manifest_root(path)
        for key, is_settings, line in calls:
            modules = sites[root, (key, is_settings)]
            modules[path] = min(line, modules.get(path, line))
    return sites


def _settings_calls(
    path: str, packed: str, names: set[str], known: set[tuple[str, str]]
) -> Iterator[tuple[str, bool, int]]:
    if not any(name + ":" in packed for name in names):
        return
    for row in packed.splitlines():
        target, caller, line = row.split(":")
        if target in names and (not caller or (path, caller) in known):
            yield target, True, int(line)


def _dup(path: str, line: int, key: tuple[str, bool], others: str) -> Finding:
    how = "with @lru_cache or " if key[1] else ""
    msg = f"singleton {'settings' if key[1] else 'resource'} '{key[0]}' constructed in multiple modules (also in {others}); construct once {how}in lifespan/composition root and inject it"
    return Finding(path, line, CHECK_ID, Severity.ERROR, msg)


def check_singleton_resources(paths: list[str]) -> list[Finding]:
    has_py = any(p.endswith(".py") for p in paths)
    has_js = any(p.lower().endswith(SCRIPT_SUFFIXES) for p in paths)
    if not has_py and not has_js:
        return []
    sources = repository_import_graph(paths)[0]
    checked = set(paths)
    sites: _Sites = _sites(_collect(sources)) if has_py else defaultdict(dict)
    if has_js:
        for key, modules in script_singleton_sites(sources).items():
            sites[key].update(modules)
    duplicates = (
        _dup(p, m[p], k, ", ".join(sorted(m.keys() - {p})))
        for (_, k), m in sites.items()
        if len(m) > 1
        for p in m.keys() & checked
    )
    return sorted(duplicates, key=lambda f: (f.path, f.line, f.message))


CHECK = PathCheck(CHECK_ID, "Duplicate Singleton Resource Construction", SUMMARY, check_singleton_resources)
