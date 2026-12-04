import ast
import json
import os
import posixpath
import re
import tomllib
from collections import defaultdict, deque
from pathlib import Path, PurePosixPath

from pristine.checks.definitions import PathCheck
from pristine.contract import ContractError, contract_relative, load_contract, matches_glob
from pristine.files.discovery import relative_to
from pristine.files.path_roles import holds_test_material, is_test_path
from pristine.imports.barrels import is_pure_barrel
from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.repository import repository_import_graph, repository_root
from pristine.imports.script_imports import candidate_paths
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-12"
PYTHON_INIT = "__init__.py"
CONFTEST = "conftest.py"
ROOT_FILE_NAMES = frozenset(
    {CONFTEST, "__main__.py", "main.py", "app.py", "cli.py", "wsgi.py", "asgi.py", "index.tsx", "main.tsx"}
    | {"main.ts", "App.tsx"}
)
ROOT_DIRS = frozenset({"pages", "routes", "migrations", "alembic", "scripts"})
BUILD_PREFIXES = ("dist/", "build/")
EXTERNAL_PREFIXES = ("http://", "https://", "//", "data:")
MAIN_GUARD = re.compile(r"^if\s+__name__\s*==\s*['\"]__main__['\"]\s*:", re.MULTILINE)
HTML_SCRIPT_SRC = re.compile(r"""<script\b[^>]*\bsrc\s*=\s*["']([^"']+)["']""", re.IGNORECASE)
ZERO_MSG = "unreachable production module with zero importers; remove dead code or wire it from an entrypoint"
TEST_MSG = "module is only imported by tests and unreachable from production entrypoints; remove dead code or wire it"


def _table(value: object, key: str) -> dict[object, object]:
    entry = value.get(key) if isinstance(value, dict) else None
    return dict[object, object](entry) if isinstance(entry, dict) else {}


def _manifest_dirs(paths: list[str], sources: dict[str, SourceFile]) -> list[tuple[Path, str]]:
    current = os.path.realpath(os.getcwd())
    rel_dirs = {"."} | {str(PurePosixPath(p).parent) for p in (*paths, *sources)}
    found = {Path(rel).resolve(): "" if rel == "." else rel for rel in sorted(rel_dirs)}
    if (root := repository_root(Path(current))) is not None and root.resolve() not in found:
        rel_root = relative_to(root.resolve().as_posix(), current)
        found[root.resolve()] = "" if rel_root == "." else rel_root
    return list(found.items())


def _pyproject_modules(directory: Path) -> set[str]:
    try:
        manifest = tomllib.loads((directory / "pyproject.toml").read_text(encoding="utf-8"))
    except OSError, UnicodeDecodeError, tomllib.TOMLDecodeError:
        return set()
    project, poetry = _table(manifest, "project"), _table(_table(manifest, "tool"), "poetry")
    tables = [_table(project, "scripts"), _table(project, "gui-scripts"), _table(poetry, "scripts")]
    tables.extend(dict[object, object](g) for g in _table(project, "entry-points").values() if isinstance(g, dict))
    targets = (t for entries in tables for t in entries.values() if isinstance(t, str))
    return {t.partition(":")[0].strip() for t in targets if t.strip()}


def _collect_strings(value: object) -> list[str]:
    if isinstance(value, str):
        return [value]
    if isinstance(value, list):
        return [item for el in value for item in _collect_strings(el)]
    return [item for el in value.values() for item in _collect_strings(el)] if isinstance(value, dict) else []


def _script_targets_in(directory: Path, rel_dir: str) -> list[str]:
    raw_targets: list[str] = []
    try:
        pkg = json.loads((directory / "package.json").read_text(encoding="utf-8"))
    except OSError, UnicodeDecodeError, ValueError:
        pkg = None
    if isinstance(pkg, dict):
        raw_targets.extend(item for k in ("main", "module", "bin", "exports") for item in _collect_strings(pkg.get(k)))
    try:
        html = (directory / "index.html").read_text(encoding="utf-8", errors="replace")
    except OSError:
        html = ""
    raw_targets.extend(m.group(1).strip() for m in HTML_SCRIPT_SRC.finditer(html))
    local = (t for t in raw_targets if t and not t.startswith(EXTERNAL_PREFIXES))
    stripped = (t.split("?", 1)[0].split("#", 1)[0].lstrip("/") for t in local)
    return [posixpath.normpath(posixpath.join(rel_dir, t) if rel_dir else t) for t in stripped]


def _resolve_script(target: str, known: set[str]) -> str | None:
    variants = [target, *(f"src/{target[len(p) :]}" for p in BUILD_PREFIXES if target.startswith(p))]
    return next((c for v in variants for c in candidate_paths(v) if c in known), None)


def _defines_dunder_all(text: str) -> bool:
    try:
        body = ast.parse(text).body
    except SyntaxError, ValueError:
        return False
    assigns = [t for s in body if isinstance(s, ast.Assign) for t in s.targets]
    ann_assigns = [s.target for s in body if isinstance(s, ast.AnnAssign)]
    return any(isinstance(t, ast.Name) and t.id == "__all__" for t in (*assigns, *ann_assigns))


def _is_static_root(path: str, source: SourceFile, sources: dict[str, SourceFile]) -> bool:
    pure = PurePosixPath(path)
    if pure.name == CONFTEST:
        return not any(holds_test_material(part) for part in pure.parts[:-1])
    if is_test_path(pure):
        return False
    if pure.name in ROOT_FILE_NAMES or any(part.lower() in ROOT_DIRS for part in pure.parts[:-1]):
        return True
    if pure.suffix == ".py" and (source.text.startswith("#!") or MAIN_GUARD.search(source.text) is not None):
        return True
    return (
        pure.name == PYTHON_INIT
        and str(pure.parent.parent / PYTHON_INIT) not in sources
        and _defines_dunder_all(source.text)
    )


def _contract_roots(paths: list[str], sources: dict[str, SourceFile]) -> set[str]:
    anchor = next((Path(p) for p in paths if Path(p).exists()), Path("."))
    try:
        contract = load_contract(anchor)
    except ContractError:
        return set()
    globs = contract.entrypoints
    return {p for p in sources if any(matches_glob(contract_relative(p, contract.root_dir), g) for g in globs)}


def _matches_py(path: str, suffixes: list[tuple[str, ...]]) -> bool:
    parts = PurePosixPath(path).with_suffix("").parts
    clean = parts[:-1] if parts and parts[-1] == "__init__" else parts
    return path.endswith(".py") and any(clean[-len(s) :] == s for s in suffixes)


def _discover_roots(paths: list[str], sources: dict[str, SourceFile]) -> set[str]:
    known = set(sources)
    roots = {p for p, src in sources.items() if _is_static_root(p, src, sources)} | _contract_roots(paths, sources)
    py_modules: set[str] = set()
    script_targets: list[str] = []
    for directory, rel_dir in _manifest_dirs(paths, sources):
        py_modules.update(_pyproject_modules(directory))
        script_targets.extend(_script_targets_in(directory, rel_dir))
    suffixes = [tuple(dotted.split(".")) for dotted in py_modules]
    roots.update(p for p in sources if _matches_py(p, suffixes))
    roots.update(res for t in script_targets if (res := _resolve_script(t, known)) is not None)
    return roots


def _reachability(
    roots: set[str], sources: dict[str, SourceFile], edges: list[ImportEdge]
) -> tuple[set[str], dict[str, set[str]]]:
    outgoing, importers = defaultdict[str, set[str]](set), defaultdict[str, set[str]](set)
    for edge in edges:
        if edge.source != edge.target:
            outgoing[edge.source].add(edge.target)
            importers[edge.target].add(edge.source)
    reachable, queue = set(roots), deque(roots)
    while queue:
        cur = queue.popleft()
        parents = PurePosixPath(cur).parents if cur.endswith(".py") else ()
        unseen = (outgoing.get(cur, set()) | {i for p in parents if (i := str(p / PYTHON_INIT)) in sources}) - reachable
        reachable.update(unseen)
        queue.extend(unseen)
    return reachable, importers


def _unreachable_finding(path: str, incoming: set[str]) -> Finding | None:
    if not incoming:
        return Finding(path, 1, CHECK_ID, Severity.WARNING, ZERO_MSG)
    is_test_only = all(is_test_path(PurePosixPath(imp)) for imp in incoming)
    return Finding(path, 1, CHECK_ID, Severity.WARNING, TEST_MSG) if is_test_only else None


def check_dead_modules(paths: list[str]) -> list[Finding]:
    sources, edges = repository_import_graph(paths)
    if not (roots := _discover_roots(paths, sources)):
        return []
    reachable, importers = _reachability(roots, sources, edges)
    live = (p for p in sorted(set(paths)) if p in sources and p not in reachable and not is_test_path(PurePosixPath(p)))
    return [
        f
        for p in live
        if not is_pure_barrel(p, sources[p].text)
        and (f := _unreachable_finding(p, importers.get(p, set()))) is not None
    ]


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Unreachable Production Modules",
    summary=(
        "Production modules unreachable from discovered entrypoints (pyproject scripts/entry-points, "
        "package.json main/module/bin/exports, index.html scripts, standard entrypoint filenames/folders, "
        "__main__ guards, package root __init__.py with __all__, or contract.entrypoints) with zero importers "
        "or only test importers. Skips tests, pure barrels, and repositories with no discovered entrypoints."
    ),
    run=check_dead_modules,
)
