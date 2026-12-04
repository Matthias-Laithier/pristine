import re
from collections import defaultdict
from itertools import islice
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
MIGRATION_FOLDER_NAMES = frozenset({"alembic", "migrate"})
PYTHON_MODULE_RUN = re.compile(r"""['"]-m['"]\s*,\s*['"]([A-Za-z_][\w.]*)['"]""")
MESSAGE = "production module is not imported directly or transitively by any test; add behavioral tests covering it"


def _ecosystem(path: str) -> str | None:
    dot = path.rfind(".")
    if dot <= path.rfind("/") + 1:
        return None
    suffix = path[dot:].lower()
    if suffix == PYTHON_SUFFIX:
        return PYTHON_ECOSYSTEM
    return SCRIPT_ECOSYSTEM if suffix in SCRIPT_SUFFIXES else None


def _has_enough_lines(text: str) -> bool:
    non_blank = (line for line in text.splitlines() if line.strip())
    return sum(1 for _ in islice(non_blank, MIN_NON_BLANK_LINES)) >= MIN_NON_BLANK_LINES


def _is_exempt_production_file(path: str, source: SourceFile) -> bool:
    slash = path.rfind("/")
    name = path[slash + 1 :]
    lower_name = name.lower()
    if (
        name in EXEMPT_FILE_NAMES
        or lower_name.endswith(TYPE_DECLARATION_SUFFIXES)
        or ".stories." in lower_name
        or ".config." in lower_name
    ):
        return True
    if slash > 0 and any(
        (low := part.lower()) in MIGRATION_FOLDER_NAMES or "migration" in low for part in path[:slash].split("/")
    ):
        return True
    if is_generated(source.text) or not _has_enough_lines(source.text):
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


def _add_python_m_edges(
    outgoing: dict[str, set[str]], sources: dict[str, SourceFile], m_sources: list[tuple[str, str]]
) -> None:
    module_targets = _python_module_targets(sources)
    for path, text in m_sources:
        targets = {
            target
            for match in PYTHON_MODULE_RUN.finditer(text)
            for target in module_targets.get(group_text(match, 1) or "", ())
            if target != path
        }
        if targets:
            outgoing[path].update(targets)


def _build_outgoing(sources: dict[str, SourceFile], edges: list[ImportEdge]) -> dict[str, set[str]]:
    outgoing: dict[str, set[str]] = defaultdict(set)
    for edge in edges:
        if edge.source != edge.target:
            outgoing[edge.source].add(edge.target)
    m_sources = [(p, s.text) for p, s in sources.items() if p.endswith(PYTHON_SUFFIX) and "-m" in s.text]
    if m_sources:
        _add_python_m_edges(outgoing, sources, m_sources)
    return outgoing


def _parent_inits(current: str, inits: set[str]) -> list[str]:
    found: list[str] = []
    idx = current.rfind("/")
    while idx > 0:
        if (init := f"{current[:idx]}/{PACKAGE_INIT}") in inits:
            found.append(init)
        idx = current.rfind("/", 0, idx)
    if PACKAGE_INIT in inits:
        found.append(PACKAGE_INIT)
    return found


def _reachable_from(starts: list[str], outgoing: dict[str, set[str]], sources: dict[str, SourceFile]) -> set[str]:
    inits = {p for p in sources if p == PACKAGE_INIT or p.endswith("/" + PACKAGE_INIT)}
    visited = set(starts)
    pending = list(starts)
    while pending:
        current = pending.pop()
        neighbors = list(outgoing.get(current, ()))
        if inits and current.endswith(PYTHON_SUFFIX):
            neighbors.extend(_parent_inits(current, inits))
        unseen = [target for target in neighbors if target not in visited]
        visited.update(unseen)
        pending.extend(unseen)
    return visited


def check_test_reachability(paths: list[str]) -> list[Finding]:
    sources, edges = repository_import_graph(paths)
    test_paths = {path for path in sources if is_test_path(PurePosixPath(path))}
    test_files = [path for path in test_paths if path != PACKAGE_INIT and not path.endswith("/" + PACKAGE_INIT)]
    tested_ecosystems = {eco for path in test_files if (eco := _ecosystem(path)) is not None}
    if not tested_ecosystems:
        return []
    reachable = _reachable_from(test_files, _build_outgoing(sources, edges), sources)
    return [
        Finding(path, 1, CHECK_ID, Severity.WARNING, MESSAGE)
        for path in sorted(set(paths))
        if path in sources
        and path not in reachable
        and path not in test_paths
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
