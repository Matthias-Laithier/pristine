import ast
import re
from collections import defaultdict
from functools import lru_cache
from pathlib import PurePosixPath

from pristine.files.path_roles import PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material, is_test_path
from pristine.imports.edges import SourceFile
from pristine.imports.import_cache import ImportCache, read_with_stat
from pristine.imports.repository import StatMap, parsed_ast, session_file_stats

PYTHON_INIT, CACHE_NAME, FLAG_FIELDS = "__init__.py", "dead-modules-v2", 2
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
MAIN_GUARD = re.compile(r"^if\s+__name__\s*==\s*['\"]__main__['\"]\s*:", re.MULTILINE)


def _is_test_dir(parent: str, dir_cache: dict[str, bool]) -> bool:
    if parent not in dir_cache:
        dir_cache[parent] = any(holds_test_material(p) for p in parent.split("/") if p != ".")
    return dir_cache[parent]


def is_test_str(path: str, dir_cache: dict[str, bool]) -> bool:
    slash = path.rfind("/")
    if "//" in path or slash == len(path) - 1:
        return is_test_path(PurePosixPath(path))
    if slash > 0 and _is_test_dir(path[:slash], dir_cache):
        return True
    name = path[slash + 1 :] if slash >= 0 else path
    return name == PYTEST_CONFTEST or (
        ("test" in name or ".spec." in name) and TEST_FILE_NAME.fullmatch(name) is not None
    )


@lru_cache(maxsize=16384)
def _is_root_dir(parent: str) -> bool:
    return any(part.lower() in ROOT_DIRS for part in parent.split("/"))


def is_path_root(path: str, dir_tests: dict[str, bool], *, known_test: bool | None = None) -> bool | None:
    slash = path.rfind("/")
    name = path[slash + 1 :] if slash >= 0 else path
    parent = path[:slash] if slash > 0 else ""
    if name == "conftest.py":
        return True if not parent or not _is_test_dir(parent, dir_tests) else None
    if is_test_str(path, dir_tests) if known_test is None else known_test:
        return None
    if name in ROOT_FILE_NAMES:
        return True
    dot = name.rfind(".")
    if 0 < dot < len(name) - 1:
        if name[dot:] in NEXT_APP_SUFFIXES and name[:dot] in NEXT_APP_STEMS:
            return True
        if "." in name[:dot] and ".config." in name.lower():
            return True
    return bool(parent) and _is_root_dir(parent)


def _defines_dunder_all(path: str, text: str) -> bool:
    if "__all__" not in text or (tree := parsed_ast(path, text)) is None:
        return False
    assigns = [t for s in tree.body if isinstance(s, ast.Assign) for t in s.targets]
    ann_assigns = [s.target for s in tree.body if isinstance(s, ast.AnnAssign)]
    return any(isinstance(t, ast.Name) and t.id == "__all__" for t in (*assigns, *ann_assigns))


def _is_root_init(path: str, sources: dict[str, SourceFile]) -> tuple[bool, bool]:
    slash = path.rfind("/")
    if path[slash + 1 :] != PYTHON_INIT:
        return False, False
    if slash <= 0:
        return True, False
    gp_slash = path.rfind("/", 0, slash)
    parent_init = (
        f"{path[:gp_slash]}/{PYTHON_INIT}" if gp_slash > 0 else (f"/{PYTHON_INIT}" if gp_slash == 0 else PYTHON_INIT)
    )
    return True, parent_init not in sources


def _decode_flags(raw: object) -> list[int] | None:
    if isinstance(raw, list) and len(raw) == FLAG_FIELDS and type(raw[0]) is int and type(raw[1]) is int:
        return [raw[0], raw[1]]
    return None


def _is_py_content_root(path: str, sources: dict[str, SourceFile], cache: ImportCache | None, stats: StatMap) -> bool:
    is_init, is_root_init = _is_root_init(path, sources)
    if cache is None:
        text = sources[path].text
        has_main = text.startswith("#!") or ("__main__" in text and MAIN_GUARD.search(text) is not None)
        return has_main or (is_root_init and _defines_dunder_all(path, text))
    in_stats = path in stats
    raw = cache.raw_hit(path, stats[path]) if in_stats else None
    if isinstance(raw, list) and len(raw) == FLAG_FIELDS and type(raw[0]) is int and type(raw[1]) is int:
        return bool(raw[0]) or (is_root_init and bool(raw[1]))
    hit, sig = (
        cache.lookup(path, _decode_flags, stat_result=stats[path]) if in_stats else cache.lookup(path, _decode_flags)
    )
    if hit is not None:
        return bool(hit[1][0]) or (is_root_init and bool(hit[1][1]))
    loaded = read_with_stat(path)
    text = sources[path].text if loaded is None else loaded[0]
    has_main = text.startswith("#!") or ("__main__" in text and MAIN_GUARD.search(text) is not None)
    has_all = not has_main and is_init and _defines_dunder_all(path, text)
    if loaded is not None:
        cache.record(path, sig, loaded[1], generated=False, encoded=[int(has_main), int(has_all)])
    return has_main or (is_root_init and has_all)


def _matches_any(path: str, targets: list[tuple[str, str]] | None) -> bool:
    return targets is not None and any(path == exact or path.endswith(sfx) for exact, sfx in targets)


def match_py_modules(sources: dict[str, SourceFile], py_mods: set[str]) -> set[str]:
    file_targets: dict[str, list[tuple[str, str]]] = defaultdict(list)
    init_targets: dict[str, list[tuple[str, str]]] = defaultdict(list)
    for mod in py_mods:
        rel, last = mod.replace(".", "/"), mod.rsplit(".", 1)[-1]
        file_targets[f"{last}.py"].append((f"{rel}.py", f"/{rel}.py"))
        init_targets[last].append((f"{rel}/{PYTHON_INIT}", f"/{rel}/{PYTHON_INIT}"))
    matched: set[str] = set()
    ft_get, it_get = file_targets.get, init_targets.get
    for p in sources:
        if not p.endswith(".py"):
            continue
        slash = p.rfind("/")
        name = p[slash + 1 :] if slash >= 0 else p
        targets = (
            (it_get(p[p.rfind("/", 0, slash) + 1 : slash]) if slash > 0 else None)
            if name == PYTHON_INIT
            else ft_get(name)
        )
        if _matches_any(p, targets):
            matched.add(p)
    return matched


def find_py_content_roots(candidates: list[str], sources: dict[str, SourceFile]) -> set[str]:
    if not candidates:
        return set()
    cache, stats = ImportCache.open(CACHE_NAME), session_file_stats()
    roots = {path for path in candidates if _is_py_content_root(path, sources, cache, stats)}
    if cache is not None:
        cache.save()
    return roots
