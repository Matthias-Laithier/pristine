from collections import defaultdict
from collections.abc import Iterator

from pristine.checks.composition.architecture.singleton_resources.file_facts import Facts, extract, file_facts, may_call
from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material
from pristine.imports import import_cache, repository
from pristine.imports.edges import SourceFile
from pristine.reports.findings import Finding, Severity

CHECK_ID, CACHE_NAME = "DEP-10", "singleton-resources-v1"
EXEMPT_DIRS = frozenset({"tests", "migrations", "alembic", "scripts"})
SUMMARY = "Detects heavyweight singleton resources (database engines/pools, Redis clients, HTTP client pools, AI/vector/cloud SDK clients, and pydantic-settings BaseSettings subclasses) constructed in more than one non-test Python module. Tests, migrations, alembic, scripts, and __main__.py are exempt."

type _Sites = dict[tuple[str, tuple[str, bool]], dict[str, int]]


def _settings(rows: list[tuple[str, str]]) -> tuple[set[str], set[tuple[str, str]]]:
    known = {(p, row[2:]) for p, row in rows if row.startswith("D:")}
    edges = [(p, row[0], *row[2:].split(":")) for p, row in rows if row[0] != "D"]
    while True:
        names = {name for _, name in known}
        added = {(p, name) for p, kind, name, base in edges if ((p, base) in known if kind == "L" else base in names)}
        if added <= known:
            return names, known
        known |= added


def _exempt(directory: str) -> bool:
    return any(p.lower() in EXEMPT_DIRS or holds_test_material(p) for p in directory.split("/"))


def _eligible_sources(sources: dict[str, SourceFile]) -> Iterator[SourceFile]:
    dirs = dict[str, bool]()
    for path in (path for path in sources if path.endswith(".py")):
        directory, _, name = path.rpartition("/")
        if directory not in dirs:
            dirs[directory] = _exempt(directory)
        if dirs[directory] or name in {PYTEST_CONFTEST, "__main__.py"} or TEST_FILE_NAME.fullmatch(name):
            continue
        yield sources[path]


def _collect(sources: dict[str, SourceFile]) -> dict[str, Facts]:
    eligible = _eligible_sources(sources)
    if (cache := import_cache.ImportCache.open(CACHE_NAME)) is None:
        return _collect_uncached(list(eligible))
    stats = repository.session_file_stats()
    result = {source.path: facts for source in eligible if (facts := file_facts(source, cache, stats))}
    cache.save()
    return result


def _collect_uncached(sources: list[SourceFile]) -> dict[str, Facts]:
    facts = {
        src.path: rows
        for src in sources
        if "class " in src.text and (rows := extract(src.path, src.text, classes_only=True))
    }
    names, _ = _settings([(p, row) for p, rows in facts.items() for row, flag in rows if flag == 0])
    facts.update((src.path, extract(src.path, src.text)) for src in sources if may_call(src.text, names))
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
        root = repository.nearest_manifest_root(path)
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
    if not any(p.endswith(".py") for p in paths):
        return []
    checked, sites = set(paths), _sites(_collect(repository.repository_import_graph(paths)[0]))
    duplicates = (
        _dup(p, m[p], k, ", ".join(sorted(m.keys() - {p})))
        for (_, k), m in sites.items()
        if len(m) > 1
        for p in m.keys() & checked
    )
    return sorted(duplicates, key=lambda f: (f.path, f.line, f.message))


CHECK = PathCheck(CHECK_ID, "Duplicate Singleton Resource Construction", SUMMARY, check_singleton_resources)
