import ast
import json
import os
import posixpath
import re
import tomllib
from pathlib import Path, PurePosixPath

from pristine.contract import ContractError, contract_relative, load_contract, matches_glob
from pristine.files.discovery import relative_to
from pristine.files.path_roles import holds_test_material, is_test_path
from pristine.imports.edges import SourceFile
from pristine.imports.repository import parsed_ast, project_scope_root, repository_root
from pristine.imports.script_imports import candidate_paths

PYTHON_INIT = "__init__.py"
ROOT_FILE_NAMES = frozenset(
    {"conftest.py", "__main__.py", "main.py", "app.py", "cli.py", "wsgi.py", "asgi.py"}
    | {"index.tsx", "index.jsx", "main.tsx", "main.jsx", "main.ts", "main.js", "App.tsx", "App.jsx"}
)
NEXT_APP_STEMS = frozenset(
    {"page", "layout", "route", "loading", "error", "not-found", "template", "default"}
    | {"global-error", "middleware", "instrumentation"}
)
NEXT_APP_SUFFIXES = frozenset({".ts", ".tsx", ".js", ".jsx"})
ROOT_DIRS = frozenset({"pages", "routes", "migrations", "alembic", "scripts"})
BUILD_PREFIXES = ("dist/", "build/")
EXTERNAL_PREFIXES = ("http://", "https://", "//", "data:")
MAX_JSON_DEPTH = 64
MAX_JSON_ITEMS = 4096
MAIN_GUARD = re.compile(r"^if\s+__name__\s*==\s*['\"]__main__['\"]\s*:", re.MULTILINE)
HTML_SCRIPT_SRC = re.compile(r"""<script\b[^>]*\bsrc\s*=\s*["']([^"']+)["']""", re.IGNORECASE)


def _table(value: object, key: str) -> dict[object, object]:
    entry = value.get(key) if isinstance(value, dict) else None
    return dict[object, object](entry) if isinstance(entry, dict) else {}


def _walk_ancestors(start: Path, stop: Path, current: str, found: dict[Path, str]) -> None:
    cur = start
    while cur not in found:
        rel = relative_to(cur.as_posix(), current)
        found[cur] = "" if rel == "." else rel
        if cur in {stop, cur.parent} or not cur.is_relative_to(stop):
            break
        cur = cur.parent


def _manifest_dirs(paths: list[str], sources: dict[str, SourceFile]) -> list[tuple[Path, str]]:
    current = os.path.realpath(os.getcwd())
    current_path = Path(current)
    raw_dirs = {os.path.dirname(p) for p in (*paths, *sources)}
    starts = {current_path} | {Path(d).resolve() for d in raw_dirs if d}
    found: dict[Path, str] = {}
    for start in sorted(starts):
        scope = project_scope_root(start) or repository_root(start)
        stop = scope.resolve() if scope is not None else current_path
        _walk_ancestors(start, stop, current, found)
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
    result: list[str] = []
    stack: list[tuple[object, int]] = [(value, 0)]
    visited = 0
    while stack and visited < MAX_JSON_ITEMS:
        current, depth = stack.pop()
        visited += 1
        if isinstance(current, str):
            result.append(current)
            continue
        if depth >= MAX_JSON_DEPTH:
            continue
        items = (
            list(current) if isinstance(current, list) else list(current.values()) if isinstance(current, dict) else []
        )
        stack.extend((item, depth + 1) for item in reversed(items))
    return result


def _script_target_variants(raw: str, rel_dir: str) -> list[str]:
    cleaned = posixpath.normpath(raw.split("?", 1)[0].split("#", 1)[0].lstrip("/"))
    variants = [cleaned, *(f"src/{cleaned[len(p) :]}" for p in BUILD_PREFIXES if cleaned.startswith(p))]
    return [posixpath.normpath(posixpath.join(rel_dir, v) if rel_dir else v) for v in variants]


def _script_targets_in(directory: Path, rel_dir: str) -> list[str]:
    raw_targets: list[str] = []
    try:
        pkg = json.loads((directory / "package.json").read_text(encoding="utf-8"))
    except OSError, UnicodeDecodeError, ValueError, RecursionError:
        pkg = None
    if isinstance(pkg, dict):
        raw_targets.extend(item for k in ("main", "module", "bin", "exports") for item in _collect_strings(pkg.get(k)))
    try:
        html = (directory / "index.html").read_text(encoding="utf-8", errors="replace")
    except OSError:
        html = ""
    if "<script" in html.lower():
        raw_targets.extend(m.group(1).strip() for m in HTML_SCRIPT_SRC.finditer(html))
    local = (t for t in raw_targets if t and not t.startswith(EXTERNAL_PREFIXES))
    return [variant for t in local for variant in _script_target_variants(t, rel_dir)]


def _defines_dunder_all(path: str, text: str) -> bool:
    if "__all__" not in text or (tree := parsed_ast(path, text)) is None:
        return False
    assigns = [t for s in tree.body if isinstance(s, ast.Assign) for t in s.targets]
    ann_assigns = [s.target for s in tree.body if isinstance(s, ast.AnnAssign)]
    return any(isinstance(t, ast.Name) and t.id == "__all__" for t in (*assigns, *ann_assigns))


def _is_static_root(path: str, source: SourceFile, sources: dict[str, SourceFile]) -> bool:
    pure = PurePosixPath(path)
    if pure.name == "conftest.py":
        return not any(holds_test_material(part) for part in pure.parts[:-1])
    if is_test_path(pure):
        return False
    is_next_route = pure.stem in NEXT_APP_STEMS and pure.suffix in NEXT_APP_SUFFIXES
    if pure.name in ROOT_FILE_NAMES or is_next_route or ".config." in pure.name.lower():
        return True
    if any(part.lower() in ROOT_DIRS for part in pure.parts[:-1]):
        return True
    if pure.suffix == ".py" and (
        source.text.startswith("#!") or ("__main__" in source.text and MAIN_GUARD.search(source.text) is not None)
    ):
        return True
    return (
        pure.name == PYTHON_INIT
        and str(pure.parent.parent / PYTHON_INIT) not in sources
        and _defines_dunder_all(path, source.text)
    )


def _contract_roots(paths: list[str], sources: dict[str, SourceFile]) -> set[str]:
    anchor = next((Path(p) for p in paths if Path(p).exists()), Path("."))
    try:
        contract = load_contract(anchor)
    except ContractError:
        return set()
    globs = contract.entrypoints
    if not globs:
        return set()
    return {p for p in sources if any(matches_glob(contract_relative(p, contract.root_dir), g) for g in globs)}


def _matches_py(path: str, suffixes: list[tuple[str, ...]]) -> bool:
    if not path.endswith(".py"):
        return False
    parts = PurePosixPath(path).with_suffix("").parts
    clean = parts[:-1] if parts and parts[-1] == "__init__" else parts
    return any(clean[-len(s) :] == s for s in suffixes)


def discover_entrypoint_roots(paths: list[str], sources: dict[str, SourceFile], *, has_edges: bool) -> set[str]:
    known, py_mods, js_targets = set(sources), set[str](), list[str]()
    for directory, rel_dir in _manifest_dirs(paths, sources):
        py_mods.update(_pyproject_modules(directory))
        js_targets.extend(_script_targets_in(directory, rel_dir))
    suffixes = [tuple(d.split(".")) for d in py_mods]
    manifest = _contract_roots(paths, sources)
    if suffixes:
        manifest.update(p for p in sources if _matches_py(p, suffixes))
    manifest.update(
        res for t in js_targets if (res := next((c for c in candidate_paths(t) if c in known), None)) is not None
    )
    if not has_edges and not manifest:
        return set()
    return manifest | {p for p, src in sources.items() if _is_static_root(p, src, sources)}
