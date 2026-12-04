import re
from collections import defaultdict
from pathlib import PurePosixPath

from pristine.checks.definitions import PathCheck
from pristine.files.classification import is_generated
from pristine.files.path_roles import is_test_path
from pristine.imports.barrels import is_pure_barrel
from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.repository import repository_import_graph
from pristine.reports.findings import Finding, Severity
from pristine.syntax.match_groups import group_text

CHECK_ID = "TEST-9"
MIN_NON_BLANK_LINES = 20
PYTHON_ECOSYSTEM = "python"
SCRIPT_ECOSYSTEM = "script"
PYTHON_SUFFIX = ".py"
PACKAGE_INIT = "__init__.py"
PACKAGE_MAIN_STEM = "__main__"
SCRIPT_SUFFIXES = frozenset({".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts"})
EXEMPT_FILE_NAMES = frozenset({"types.py", "schemas.py", "__main__.py", "conftest.py", "paths.py"})
TYPE_DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
STORY_MARKER = ".stories."
CONFIG_MARKER = ".config."
MIGRATION_FOLDER_MARKER = "migration"
MIGRATION_FOLDER_NAMES = frozenset({"alembic", "migrate"})
PYTHON_MODULE_RUN = re.compile(r"""['"]-m['"]\s*,\s*['"]([A-Za-z_][\w.]*)['"]""")
MESSAGE = "production module is not imported directly or transitively by any test; add behavioral tests covering it"


def _ecosystem(path: str) -> str | None:
    suffix = PurePosixPath(path).suffix.lower()
    if suffix == PYTHON_SUFFIX:
        return PYTHON_ECOSYSTEM
    return SCRIPT_ECOSYSTEM if suffix in SCRIPT_SUFFIXES else None


def _is_exempt_production_file(path: str, source: SourceFile) -> bool:
    pure = PurePosixPath(path)
    lower_name = pure.name.lower()
    if is_test_path(pure) or pure.name in EXEMPT_FILE_NAMES or lower_name.endswith(TYPE_DECLARATION_SUFFIXES):
        return True
    if STORY_MARKER in lower_name or CONFIG_MARKER in lower_name or is_generated(source.text):
        return True
    is_migration = any(
        part.lower() in MIGRATION_FOLDER_NAMES or MIGRATION_FOLDER_MARKER in part.lower() for part in pure.parent.parts
    )
    if is_migration or sum(1 for line in source.text.splitlines() if line.strip()) < MIN_NON_BLANK_LINES:
        return True
    return is_pure_barrel(path, source.text)


def _add_suffixes(by_suffix: dict[str, list[str]], parts: list[str], path: str) -> None:
    for index in range(len(parts)):
        by_suffix[".".join(parts[index:])].append(path)


def _python_module_targets(sources: dict[str, SourceFile]) -> dict[str, list[str]]:
    by_suffix: dict[str, list[str]] = defaultdict(list)
    for path in sources:
        if not path.endswith(PYTHON_SUFFIX):
            continue
        parts = path[: -len(PYTHON_SUFFIX)].split("/")
        _add_suffixes(by_suffix, parts, path)
        if len(parts) > 1 and parts[-1] == PACKAGE_MAIN_STEM:
            _add_suffixes(by_suffix, parts[:-1], path)
    return by_suffix


def _python_m_targets(path: str, text: str, module_targets: dict[str, list[str]]) -> set[str]:
    if not path.endswith(PYTHON_SUFFIX) or "-m" not in text:
        return set()
    return {
        target
        for match in PYTHON_MODULE_RUN.finditer(text)
        for target in module_targets.get(group_text(match, 1) or "", ())
        if target != path
    }


def _build_outgoing(sources: dict[str, SourceFile], edges: list[ImportEdge]) -> dict[str, set[str]]:
    outgoing: dict[str, set[str]] = defaultdict(set)
    for edge in edges:
        if edge.source != edge.target:
            outgoing[edge.source].add(edge.target)
    module_targets = _python_module_targets(sources)
    for path, source in sources.items():
        outgoing[path].update(_python_m_targets(path, source.text, module_targets))
    return outgoing


def _reachable_from(starts: list[str], outgoing: dict[str, set[str]], sources: dict[str, SourceFile]) -> set[str]:
    visited = set(starts)
    pending = list(starts)
    while pending:
        current = pending.pop()
        parents = PurePosixPath(current).parents if current.endswith(PYTHON_SUFFIX) else ()
        parent_inits = {init for p in parents if (init := str(p / PACKAGE_INIT)) in sources}
        unseen = (outgoing[current] | parent_inits) - visited
        visited.update(unseen)
        pending.extend(unseen)
    return visited


def check_test_reachability(paths: list[str]) -> list[Finding]:
    sources, edges = repository_import_graph(paths)
    test_files = [
        path for path in sources if is_test_path(PurePosixPath(path)) and PurePosixPath(path).name != PACKAGE_INIT
    ]
    tested_ecosystems = {eco for path in test_files if (eco := _ecosystem(path)) is not None}
    if not tested_ecosystems:
        return []
    reachable = _reachable_from(test_files, _build_outgoing(sources, edges), sources)
    return [
        Finding(path, 1, CHECK_ID, Severity.WARNING, MESSAGE)
        for path in sorted(set(paths))
        if path in sources
        and path not in reachable
        and _ecosystem(path) in tested_ecosystems
        and not _is_exempt_production_file(path, sources[path])
    ]


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Untested Production Modules",
    summary=(
        "Non-test production modules (20+ non-blank lines) in an ecosystem with at least one test file that are "
        "not imported directly or transitively by any test. Pure barrels, types.py, schemas.py, .d.ts, paths.py, "
        "__main__.py, conftest.py, migrations, stories, and generated files are exempt."
    ),
    run=check_test_reachability,
)
