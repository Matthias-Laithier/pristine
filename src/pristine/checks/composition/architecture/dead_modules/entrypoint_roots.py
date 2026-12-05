import json
import os
import posixpath
import re
import tomllib
from collections import defaultdict
from pathlib import Path

from pristine.checks.composition.architecture.dead_modules.content_roots import is_path_root, matches_py
from pristine.contract import ContractError, contract_relative, load_contract, matches_glob
from pristine.files.discovery import relative_to
from pristine.imports.edges import SourceFile
from pristine.imports.repository import project_scope_root, repository_files, repository_root
from pristine.imports.script_imports import candidate_paths

MANIFEST_NAMES = frozenset({"pyproject.toml", "package.json", "index.html"})
BUILD_PREFIXES = ("dist/", "build/")
EXTERNAL_PREFIXES = ("http://", "https://", "//", "data:")
MAX_JSON_DEPTH, MAX_JSON_ITEMS = 64, 4096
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


def _add_rel_ancestors(directory: str, rel_dirs: set[str]) -> None:
    cur = directory
    while cur and cur not in rel_dirs:
        rel_dirs.add(cur)
        s = cur.rfind("/")
        cur = cur[:s] if s > 0 else ""


def _collect_ancestors(paths: list[str], sources: dict[str, SourceFile]) -> tuple[set[str], set[str]]:
    rel_dirs, ext_dirs = {""}, set[str]()
    for path in (*paths, *sources):
        slash = path.rfind("/")
        if slash <= 0:
            ext_dirs.update(("/",) if slash == 0 else ())
            continue
        cur = path[:slash]
        if cur in rel_dirs:
            continue
        if cur.startswith("/") or ".." in cur.split("/"):
            ext_dirs.add(cur)
        else:
            _add_rel_ancestors(cur, rel_dirs)
    return rel_dirs, ext_dirs


def _git_manifest_entries(
    rfiles: tuple[str, ...], current_path: Path, rel_dirs: set[str], above: dict[Path, str]
) -> list[tuple[Path, str, str]]:
    entries: list[tuple[Path, str, str]] = []
    for mf in rfiles:
        if (name := mf[mf.rfind("/") + 1 :]) not in MANIFEST_NAMES:
            continue
        slash = mf.rfind("/")
        mdir = "" if slash < 0 else ("/" if slash == 0 else mf[:slash])
        if mdir in rel_dirs:
            entries.append((current_path / mf, name, mdir))
        elif mdir.startswith("/") and (mp := Path(mdir)) in above:
            entries.append((Path(mf), name, above[mp]))
    return entries


def _manifest_entries(paths: list[str], sources: dict[str, SourceFile]) -> list[tuple[Path, str, str]]:
    current = os.path.realpath(os.getcwd())
    current_path = Path(current)
    rel_dirs, ext_dirs = _collect_ancestors(paths, sources)
    repo_root = repository_root(current_path)
    scope = project_scope_root(current_path) or repo_root
    above: dict[Path, str] = {}
    _walk_ancestors(current_path, scope.resolve() if scope is not None else current_path, current, above)
    if repo_root is not None and not ext_dirs and (rfiles := repository_files(repo_root, current)):
        return _git_manifest_entries(rfiles, current_path, rel_dirs, above)
    for ext in sorted(ext_dirs):
        start = Path(ext).resolve()
        sc = project_scope_root(start) or repository_root(start)
        _walk_ancestors(start, sc.resolve() if sc is not None else current_path, current, above)
    for rel in rel_dirs:
        above.setdefault(current_path / rel if rel else current_path, rel)
    return [(d / name, name, rel) for d, rel in above.items() for name in MANIFEST_NAMES]


def _pyproject_modules(file_path: Path) -> set[str]:
    try:
        manifest = tomllib.loads(file_path.read_text(encoding="utf-8"))
    except OSError, UnicodeDecodeError, tomllib.TOMLDecodeError:
        return set()
    project, poetry = _table(manifest, "project"), _table(_table(manifest, "tool"), "poetry")
    tables = [_table(project, "scripts"), _table(project, "gui-scripts"), _table(poetry, "scripts")]
    tables.extend(dict[object, object](g) for g in _table(project, "entry-points").values() if isinstance(g, dict))
    targets = (t for entries in tables for t in entries.values() if isinstance(t, str))
    return {t.partition(":")[0].strip() for t in targets if t.strip()}


def _collect_strings(value: object) -> list[str]:
    result, stack, visited = list[str](), [(value, 0)], 0
    while stack and visited < MAX_JSON_ITEMS:
        current, depth = stack.pop()
        visited += 1
        if isinstance(current, str):
            result.append(current)
            continue
        if depth >= MAX_JSON_DEPTH:
            continue
        items = (
            list(current)
            if isinstance(current, list)
            else (list(current.values()) if isinstance(current, dict) else [])
        )
        stack.extend((item, depth + 1) for item in reversed(items))
    return result


def _raw_script_targets(file_path: Path, name: str) -> list[str]:
    if name == "package.json":
        try:
            pkg = json.loads(file_path.read_text(encoding="utf-8"))
        except OSError, UnicodeDecodeError, ValueError, RecursionError:
            return []
        return (
            [i for k in ("main", "module", "bin", "exports") for i in _collect_strings(pkg.get(k))]
            if isinstance(pkg, dict)
            else []
        )
    try:
        html = file_path.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return []
    return [m.group(1).strip() for m in HTML_SCRIPT_SRC.finditer(html)] if "<script" in html.lower() else []


def _read_script_manifest(file_path: Path, name: str, rel_dir: str) -> list[str]:
    out: list[str] = []
    for target in _raw_script_targets(file_path, name):
        if not target or target.startswith(EXTERNAL_PREFIXES):
            continue
        cleaned = posixpath.normpath(target.split("?", 1)[0].split("#", 1)[0].lstrip("/"))
        variants = [cleaned, *(f"src/{cleaned[len(p) :]}" for p in BUILD_PREFIXES if cleaned.startswith(p))]
        out.extend(posixpath.normpath(posixpath.join(rel_dir, v) if rel_dir else v) for v in variants)
    return out


def _contract_roots(paths: list[str], sources: dict[str, SourceFile]) -> set[str]:
    anchor = next((Path(p) for p in paths if os.path.exists(p)), Path("."))
    try:
        contract = load_contract(anchor)
    except ContractError:
        return set()
    if not (globs := contract.entrypoints):
        return set()
    return {p for p in sources if any(matches_glob(contract_relative(p, contract.root_dir), g) for g in globs)}


def discover_fast_roots(
    paths: list[str], sources: dict[str, SourceFile], dir_tests: dict[str, bool], *, has_edges: bool
) -> tuple[set[str], list[str]]:
    known, py_mods, js_targets = set(sources), set[str](), list[str]()
    for file_path, name, rel_dir in _manifest_entries(paths, sources):
        if name == "pyproject.toml":
            py_mods.update(_pyproject_modules(file_path))
        else:
            js_targets.extend(_read_script_manifest(file_path, name, rel_dir))
    manifest = _contract_roots(paths, sources)
    if py_mods:
        by_len: dict[int, set[tuple[str, ...]]] = defaultdict(set)
        for mod in py_mods:
            by_len[len(tup := tuple(mod.split(".")))].add(tup)
        manifest.update(p for p in sources if matches_py(p, by_len))
    manifest.update(
        res for t in js_targets if (res := next((c for c in candidate_paths(t) if c in known), None)) is not None
    )
    if not has_edges and not manifest:
        return set(), []
    path_roots, py_candidates = set(manifest), list[str]()
    for path in sources:
        if path in path_roots:
            continue
        status = is_path_root(path, dir_tests)
        if status is True:
            path_roots.add(path)
        elif status is False and path.endswith(".py"):
            py_candidates.append(path)
    return path_roots, py_candidates
