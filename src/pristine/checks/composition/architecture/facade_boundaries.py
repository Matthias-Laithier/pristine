import ast
import posixpath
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
from pristine.imports.repository import parsed_ast, repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-8"
PYTHON_INIT, PYTHON_MAIN = "__init__.py", "__main__.py"
FACADE_NAMES = SCRIPT_INDEX_NAMES | {PYTHON_INIT}
ROOT_DIRS = frozenset({".", "src", "app", "packages", "apps"})
INTERNAL_FOLDER_NAMES = frozenset({"internal", "_internal"})
SCRIPT_NOISE = re.compile(r"//[^\n]*|/\*.*?\*/|'(?:\\.|[^'\\\n])*'|\"(?:\\.|[^\"\\\n])*\"|`(?:\\.|[^`\\])*`", re.DOTALL)
SCRIPT_EXPORT = re.compile(r"\bexport\b")
EMPTY_EXPORTS = frozenset[str]()
SUMMARY = (
    "Cross-directory imports that bypass a directory's public facade (index.{ts,tsx,js,jsx} with exports "
    "or a Python subpackage __init__.py re-exporting submodules in __all__) or import private modules "
    "(leading underscore files or internal/_internal directories). Tests are exempt."
)

type ImportCache = dict[str, dict[int, list[PythonImport]]]
type FacadeMap = dict[tuple[str, bool], Facade]


@dataclass(frozen=True)
class Facade:
    path: str
    exports: frozenset[str]


def _all_value_node(statement: ast.stmt) -> ast.expr | None:
    if isinstance(statement, ast.Assign):
        return (
            statement.value if any(isinstance(t, ast.Name) and t.id == "__all__" for t in statement.targets) else None
        )
    if isinstance(statement, ast.AnnAssign) and isinstance(statement.target, ast.Name):
        return statement.value if statement.target.id == "__all__" else None
    return None


def _python_facade_exports(path: str, text: str, package_name: str) -> frozenset[str]:
    if "__all__" not in text or (module := parsed_ast(path, text)) is None:
        return EMPTY_EXPORTS
    exports = {
        item.value
        for statement in module.body
        if isinstance(value := _all_value_node(statement), (ast.List, ast.Tuple))
        for item in value.elts
        if isinstance(item, ast.Constant) and isinstance(item.value, str)
    }
    if not exports:
        return EMPTY_EXPORTS
    reexported = {
        alias.asname or alias.name
        for stmt in module.body
        if isinstance(stmt, ast.ImportFrom)
        and (stmt.level == 1 or (stmt.level == 0 and bool(stmt.module) and package_name in stmt.module.split(".")))
        for alias in stmt.names
    }
    return frozenset(exports) if exports & reexported else EMPTY_EXPORTS


def _facade_for(path: str, source: SourceFile, sources: dict[str, SourceFile]) -> tuple[str, Facade] | None:
    if (name := posixpath.basename(path)) not in FACADE_NAMES:
        return None
    parent_dir = posixpath.dirname(path) or "."
    if parent_dir in ROOT_DIRS or is_test_path(PurePosixPath(path)):
        return None
    if name in SCRIPT_INDEX_NAMES:
        has_export = "export" in source.text and SCRIPT_EXPORT.search(SCRIPT_NOISE.sub(" ", source.text)) is not None
        return (parent_dir, Facade(path, EMPTY_EXPORTS)) if has_export else None
    grandparent = posixpath.dirname(parent_dir)
    parent_init = f"{grandparent}/{PYTHON_INIT}" if grandparent else PYTHON_INIT
    if parent_dir == "." or parent_init not in sources:
        return None
    exports = _python_facade_exports(path, source.text, posixpath.basename(parent_dir))
    return (parent_dir, Facade(path, exports)) if exports else None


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
    if not (indices := [index for index, part in enumerate(parts) if part in INTERNAL_FOLDER_NAMES]):
        return None
    index = indices[-1]
    owner = PurePosixPath(*parts[:index]) if index > 0 else PurePosixPath(".")
    return str(PurePosixPath(*parts[: index + 1])) if str(owner) in ROOT_DIRS else str(owner)


def _direct_child_name(facade_dir: str, target: PurePosixPath) -> str | None:
    if str(target.parent) == facade_dir:
        return target.stem
    return target.parent.name if target.name == PYTHON_INIT and str(target.parent.parent) == facade_dir else None


def _statements_by_line(
    source_path: str, sources: dict[str, SourceFile], cache: ImportCache
) -> dict[int, list[PythonImport]]:
    if source_path not in cache:
        grouped: dict[int, list[PythonImport]] = defaultdict(list)
        text = sources[source_path].text
        for statement in python_imports(text, tree=parsed_ast(source_path, text)):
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
    pkg = posixpath.basename(facade_dir)
    statements = _statements_by_line(edge.source, sources, cache).get(edge.line, ())
    return any(
        child_name in stmt.names and (stmt.module == pkg or stmt.module.endswith(f".{pkg}")) for stmt in statements
    )


def _crossed_facade(source_dir: str, target: PurePosixPath, facades: FacadeMap) -> tuple[str, Facade] | None:
    target_path, is_python = str(target), str(target).endswith(".py")
    for parent in reversed(target.parents):
        directory = str(parent)
        facade = facades.get((directory, is_python))
        if facade is not None and target_path != facade.path and not _is_within(directory, source_dir):
            return directory, facade
    return None


def _edge_finding(
    edge: ImportEdge, facades: FacadeMap, sources: dict[str, SourceFile], cache: ImportCache
) -> Finding | None:
    source_dir, target = posixpath.dirname(edge.source) or ".", PurePosixPath(edge.target)
    owner = _private_owner(target)
    if owner is not None and not _is_within(owner, source_dir):
        msg = f"imports private internal module '{edge.target}' across directory boundaries; expose a public contract instead"
        return Finding(edge.source, edge.line, CHECK_ID, Severity.ERROR, msg)
    crossed = _crossed_facade(source_dir, target, facades)
    if crossed is None or _uses_python_facade(edge, crossed[0], crossed[1], sources, cache):
        return None
    msg = f"bypasses facade '{crossed[1].path}' by importing internal module '{edge.target}'; import from the directory facade instead"
    return Finding(edge.source, edge.line, CHECK_ID, Severity.ERROR, msg)


def check_facade_boundaries(paths: list[str]) -> list[Finding]:
    checked = {path for path in paths if not is_test_path(PurePosixPath(path))}
    if not checked:
        return []
    sources, edges = repository_import_graph(paths)
    facades = {
        (found[0], path.endswith(".py")): found[1]
        for path, source in sorted(sources.items())
        if (found := _facade_for(path, source, sources)) is not None
    }
    checked_edges = [e for e in edges if e.source in checked and e.source != e.target]
    test_targets = {t for t in {e.target for e in checked_edges} if is_test_path(PurePosixPath(t))}
    unique = {(e.source, e.line, e.target): e for e in checked_edges if e.target not in test_targets}
    import_cache: ImportCache = {}
    findings = (_edge_finding(unique[key], facades, sources, import_cache) for key in sorted(unique))
    return [finding for finding in findings if finding is not None]


CHECK = PathCheck(CHECK_ID, "Public Facade and Private Internal Boundaries", SUMMARY, check_facade_boundaries)
