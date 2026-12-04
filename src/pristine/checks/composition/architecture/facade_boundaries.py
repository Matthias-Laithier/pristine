import ast
import re
from collections import defaultdict
from dataclasses import dataclass
from pathlib import PurePosixPath

from pristine.checks.composition.directory_direction import is_ancestor
from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import is_test_path
from pristine.imports.barrels import SCRIPT_INDEX_NAMES
from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.python_statements import PythonImport, python_imports
from pristine.imports.repository import repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-8"
PYTHON_INIT, PYTHON_MAIN = "__init__.py", "__main__.py"
ROOT_DIRS = frozenset({".", "src", "app", "packages", "apps"})
INTERNAL_FOLDER_NAMES = frozenset({"internal", "_internal"})
SCRIPT_NOISE = re.compile(r"//[^\n]*|/\*.*?\*/|'(?:\\.|[^'\\\n])*'|\"(?:\\.|[^\"\\\n])*\"|`(?:\\.|[^`\\])*`", re.DOTALL)
SCRIPT_EXPORT = re.compile(r"\bexport\b")
EMPTY_EXPORTS = frozenset[str]()

type ImportCache = dict[str, dict[int, list[PythonImport]]]
type FacadeMap = dict[tuple[str, bool], Facade]


@dataclass(frozen=True)
class Facade:
    path: str
    exports: frozenset[str]


def _all_value_node(statement: ast.stmt) -> ast.expr | None:
    if isinstance(statement, ast.Assign):
        is_all = any(isinstance(target, ast.Name) and target.id == "__all__" for target in statement.targets)
        return statement.value if is_all else None
    if isinstance(statement, ast.AnnAssign) and isinstance(statement.target, ast.Name):
        return statement.value if statement.target.id == "__all__" else None
    return None


def _string_elements(value: ast.expr | None) -> list[str]:
    if not isinstance(value, (ast.List, ast.Tuple)):
        return []
    return [item.value for item in value.elts if isinstance(item, ast.Constant) and isinstance(item.value, str)]


def _imports_from_own_submodules(statement: ast.ImportFrom, package_name: str) -> bool:
    if statement.level == 1:
        return True
    return statement.level == 0 and bool(statement.module) and package_name in statement.module.split(".")


def _python_facade_exports(text: str, package_name: str) -> frozenset[str]:
    try:
        module = ast.parse(text)
    except SyntaxError:
        return EMPTY_EXPORTS
    exports = {name for statement in module.body for name in _string_elements(_all_value_node(statement))}
    reexported = {
        alias.asname or alias.name
        for statement in module.body
        if isinstance(statement, ast.ImportFrom) and _imports_from_own_submodules(statement, package_name)
        for alias in statement.names
    }
    return frozenset(exports) if exports & reexported else EMPTY_EXPORTS


def _facade_for(path: str, source: SourceFile, sources: dict[str, SourceFile]) -> Facade | None:
    pure = PurePosixPath(path)
    if is_test_path(pure) or str(pure.parent) in ROOT_DIRS:
        return None
    if pure.name in SCRIPT_INDEX_NAMES and SCRIPT_EXPORT.search(SCRIPT_NOISE.sub(" ", source.text)):
        return Facade(path, EMPTY_EXPORTS)
    parent = pure.parent.parent
    if pure.name != PYTHON_INIT or parent == pure.parent or str(parent / PYTHON_INIT) not in sources:
        return None
    exports = _python_facade_exports(source.text, pure.parent.name)
    return Facade(path, exports) if exports else None


def _is_within(directory: str, candidate_dir: str) -> bool:
    return candidate_dir == directory or is_ancestor(directory, candidate_dir)


def _private_owner(target: PurePosixPath) -> str | None:
    is_dunder = target.stem.startswith("__") and target.stem.endswith("__")
    if (
        target.stem.startswith("_")
        and not is_dunder
        and target.stem != "__root"
        and target.name not in {PYTHON_INIT, PYTHON_MAIN}
    ):
        return str(target.parent)
    parts = target.parent.parts
    indices = [index for index, part in enumerate(parts) if part in INTERNAL_FOLDER_NAMES]
    if not indices:
        return None
    index = indices[-1]
    owner = PurePosixPath(*parts[:index]) if index > 0 else PurePosixPath(".")
    return str(PurePosixPath(*parts[: index + 1])) if str(owner) in ROOT_DIRS else str(owner)


def _direct_child_name(facade_dir: str, target: PurePosixPath) -> str | None:
    if str(target.parent) == facade_dir:
        return target.stem
    if target.name == PYTHON_INIT and str(target.parent.parent) == facade_dir:
        return target.parent.name
    return None


def _statements_by_line(
    source_path: str, sources: dict[str, SourceFile], cache: ImportCache
) -> dict[int, list[PythonImport]]:
    if source_path not in cache:
        grouped: dict[int, list[PythonImport]] = defaultdict(list)
        for statement in python_imports(sources[source_path].text):
            grouped[statement.line].append(statement)
        cache[source_path] = grouped
    return cache[source_path]


def _uses_python_facade(
    edge: ImportEdge, facade_dir: str, facade: Facade, sources: dict[str, SourceFile], cache: ImportCache
) -> bool:
    if not edge.source.endswith(".py") or not facade.exports:
        return False
    child_name = _direct_child_name(facade_dir, PurePosixPath(edge.target))
    if child_name is None or child_name not in facade.exports:
        return False
    pkg = PurePosixPath(facade_dir).name
    statements = _statements_by_line(edge.source, sources, cache).get(edge.line, ())
    return any(
        child_name in stmt.names and (stmt.module == pkg or stmt.module.endswith(f".{pkg}")) for stmt in statements
    )


def _crossed_facade(source_dir: str, target: PurePosixPath, facades: FacadeMap) -> tuple[str, Facade] | None:
    target_path = str(target)
    is_python = target_path.endswith(".py")
    for parent in reversed(target.parents):
        directory = str(parent)
        facade = facades.get((directory, is_python))
        if facade is not None and target_path != facade.path and not _is_within(directory, source_dir):
            return directory, facade
    return None


def _edge_finding(
    edge: ImportEdge, facades: FacadeMap, sources: dict[str, SourceFile], cache: ImportCache
) -> Finding | None:
    source_dir = str(PurePosixPath(edge.source).parent)
    target = PurePosixPath(edge.target)
    owner = _private_owner(target)
    if owner is not None and not _is_within(owner, source_dir):
        message = f"imports private internal module '{edge.target}' across directory boundaries; expose a public contract instead"
        return Finding(edge.source, edge.line, CHECK_ID, Severity.ERROR, message)
    crossed = _crossed_facade(source_dir, target, facades)
    if crossed is None or _uses_python_facade(edge, crossed[0], crossed[1], sources, cache):
        return None
    message = (
        f"bypasses facade '{crossed[1].path}' by importing internal module '{edge.target}'; "
        "import from the directory facade instead"
    )
    return Finding(edge.source, edge.line, CHECK_ID, Severity.ERROR, message)


def _is_checked_production_edge(edge: ImportEdge, checked: set[str]) -> bool:
    if edge.source not in checked or edge.source == edge.target:
        return False
    return not is_test_path(PurePosixPath(edge.source)) and not is_test_path(PurePosixPath(edge.target))


def check_facade_boundaries(paths: list[str]) -> list[Finding]:
    checked = set(paths)
    sources, edges = repository_import_graph(paths)
    facades = {
        (str(PurePosixPath(path).parent), path.endswith(".py")): facade
        for path, source in sorted(sources.items())
        if (facade := _facade_for(path, source, sources)) is not None
    }
    import_cache: ImportCache = {}
    unique = {
        (edge.source, edge.line, edge.target): edge for edge in edges if _is_checked_production_edge(edge, checked)
    }
    findings = (_edge_finding(unique[key], facades, sources, import_cache) for key in sorted(unique))
    return [finding for finding in findings if finding is not None]


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Public Facade and Private Internal Boundaries",
    summary=(
        "Cross-directory imports that bypass a directory's public facade (index.{ts,tsx,js,jsx} with exports "
        "or a Python subpackage __init__.py re-exporting submodules in __all__) or import private modules "
        "(leading underscore files or internal/_internal directories). Tests are exempt."
    ),
    run=check_facade_boundaries,
)
