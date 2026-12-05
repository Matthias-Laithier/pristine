import json
import os
import posixpath
import re
import tomllib
from pathlib import Path

from pristine.checks.composition.architecture.dead_modules.content_roots import is_path_root, match_py_modules
from pristine.checks.composition.architecture.dead_modules.manifests import discover_manifest_entries
from pristine.contract import ContractError, contract_relative, load_contract, matches_glob
from pristine.imports.edges import SourceFile
from pristine.imports.import_cache import ImportCache, read_with_stat
from pristine.imports.script_imports import candidate_paths

MANIFEST_CACHE_NAME = "dead-modules-manifests-v1"
BUILD_PREFIXES, EXTERNAL_PREFIXES = ("dist/", "build/"), ("http://", "https://", "//", "data:")
MAX_JSON_DEPTH, MAX_JSON_ITEMS = 64, 4096
HTML_SCRIPT_SRC = re.compile(r"""<script\b[^>]*\bsrc\s*=\s*["']([^"']+)["']""", re.IGNORECASE)


def _table(value: object, key: str) -> dict[object, object]:
    entry = value.get(key) if isinstance(value, dict) else None
    return dict[object, object](entry) if isinstance(entry, dict) else {}


def _parse_pyproject(text: str) -> list[str]:
    if "scripts" not in text and "entry-points" not in text:
        return []
    try:
        manifest = tomllib.loads(text)
    except tomllib.TOMLDecodeError:
        return []
    project, poetry = _table(manifest, "project"), _table(_table(manifest, "tool"), "poetry")
    tables = [_table(project, "scripts"), _table(project, "gui-scripts"), _table(poetry, "scripts")]
    tables.extend(dict[object, object](g) for g in _table(project, "entry-points").values() if isinstance(g, dict))
    return sorted({t.partition(":")[0].strip() for e in tables for t in e.values() if isinstance(t, str) and t.strip()})


def _collect_strings(value: object) -> list[str]:
    result, stack, visited = list[str](), [(value, 0)], 0
    while stack and visited < MAX_JSON_ITEMS:
        current, depth = stack.pop()
        visited += 1
        if isinstance(current, str):
            result.append(current)
            continue
        if depth >= MAX_JSON_DEPTH or not isinstance(current, (list, dict)):
            continue
        items = list(current) if isinstance(current, list) else list(current.values())
        stack.extend((item, depth + 1) for item in reversed(items))
    return result


def _parse_script_manifest(text: str, name: str) -> list[str]:
    if name != "package.json":
        return [m.group(1).strip() for m in HTML_SCRIPT_SRC.finditer(text)] if "<script" in text.lower() else []
    try:
        pkg = json.loads(text)
    except ValueError, RecursionError:
        return []
    if not isinstance(pkg, dict):
        return []
    return [i for k in ("main", "module", "bin", "exports") for i in _collect_strings(pkg.get(k))]


def _decode_strings(raw: object) -> list[str] | None:
    return [str(x) for x in raw] if isinstance(raw, list) and all(type(x) is str for x in raw) else None


def _cached_manifest_items(file_path: Path, name: str, cache: ImportCache | None) -> list[str]:
    key, sig = str(file_path), None
    if cache is not None:
        hit, sig = cache.lookup(key, _decode_strings)
        if hit is not None:
            return hit[1]
    if (loaded := read_with_stat(key)) is None:
        return []
    items = _parse_pyproject(loaded[0]) if name == "pyproject.toml" else _parse_script_manifest(loaded[0], name)
    if cache is not None:
        cache.record(key, sig, loaded[1], generated=False, encoded=list(items))
    return items


def _expand_script_targets(raw_targets: list[str], rel_dir: str) -> list[str]:
    out: list[str] = []
    for target in raw_targets:
        if not target or target.startswith(EXTERNAL_PREFIXES):
            continue
        cleaned = posixpath.normpath(target.split("?", 1)[0].split("#", 1)[0].lstrip("/"))
        variants = [cleaned, *(f"src/{cleaned[len(p) :]}" for p in BUILD_PREFIXES if cleaned.startswith(p))]
        out.extend(posixpath.normpath(posixpath.join(rel_dir, v) if rel_dir else v) for v in variants)
    return out


def _contract_roots(paths: list[str], sources: dict[str, SourceFile]) -> set[str]:
    try:
        c = load_contract(next((Path(p) for p in paths if os.path.exists(p)), Path(".")))
    except ContractError:
        return set()
    return (
        {p for p in sources if any(matches_glob(contract_relative(p, c.root_dir), g) for g in c.entrypoints)}
        if c.entrypoints
        else set()
    )


def _first_known(target: str, known: set[str]) -> str | None:
    return next((c for c in candidate_paths(target) if c in known), None)


def _manifest_roots(paths: list[str], sources: dict[str, SourceFile]) -> set[str]:
    known, py_mods, js_targets, mcache = set(sources), set[str](), list[str](), ImportCache.open(MANIFEST_CACHE_NAME)
    for file_path, name, rel_dir in discover_manifest_entries(paths, sources):
        if not (items := _cached_manifest_items(file_path, name, mcache)):
            continue
        if name == "pyproject.toml":
            py_mods.update(items)
        else:
            js_targets.extend(_expand_script_targets(items, rel_dir))
    if mcache is not None:
        mcache.save()
    manifest = _contract_roots(paths, sources)
    if py_mods:
        manifest.update(match_py_modules(sources, py_mods))
    manifest.update(res for t in js_targets if (res := _first_known(t, known)) is not None)
    return manifest


def discover_fast_roots(
    paths: list[str],
    sources: dict[str, SourceFile],
    dir_tests: dict[str, bool],
    test_cache: dict[str, bool],
    *,
    has_edges: bool,
) -> tuple[set[str], list[str]]:
    manifest = _manifest_roots(paths, sources)
    if not has_edges and not manifest:
        return set(), []
    path_roots, py_candidates = set(manifest), list[str]()
    for path in sources:
        if path in path_roots:
            continue
        if (status := is_path_root(path, dir_tests, known_test=test_cache.get(path))) is True:
            path_roots.add(path)
        elif status is False and path.endswith(".py"):
            py_candidates.append(path)
    return path_roots, py_candidates
