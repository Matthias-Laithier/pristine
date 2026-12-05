import ast
import os
import re
from functools import lru_cache
from pathlib import PurePosixPath

from pristine.files.path_roles import PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material, is_test_path
from pristine.imports.edges import SourceFile
from pristine.imports.import_cache import ImportCache, read_with_stat
from pristine.imports.repository import parsed_ast
from pristine.services.outcome_cache import current_cache_session

PYTHON_INIT, CACHE_NAME = "__init__.py", "dead-modules-v1"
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
    if "//" in path or path.endswith("/"):
        return is_test_path(PurePosixPath(path))
    slash, name = path.rfind("/"), path[path.rfind("/") + 1 :]
    if name == PYTEST_CONFTEST or (("test" in name or ".spec." in name) and TEST_FILE_NAME.fullmatch(name) is not None):
        return True
    return slash > 0 and _is_test_dir(path[:slash], dir_cache)


@lru_cache(maxsize=8192)
def _is_root_dir(parent: str) -> bool:
    return any(part.lower() in ROOT_DIRS for part in parent.split("/"))


def is_path_root(path: str, dir_tests: dict[str, bool]) -> bool | None:
    slash = path.rfind("/")
    name, parent = path[slash + 1 :], path[:slash] if slash > 0 else ""
    if name == "conftest.py":
        return True if not parent or not _is_test_dir(parent, dir_tests) else None
    if is_test_str(path, dir_tests):
        return None
    dot = name.rfind(".")
    is_next = 0 < dot < len(name) - 1 and name[:dot] in NEXT_APP_STEMS and name[dot:] in NEXT_APP_SUFFIXES
    if name in ROOT_FILE_NAMES or is_next or ".config." in name.lower():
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
    return [int(v) for v in raw] if isinstance(raw, list) and all(type(v) is int for v in raw) else None


def _open_cache() -> ImportCache | None:
    session = current_cache_session()
    if session is None or os.path.realpath(os.getcwd()) != os.path.realpath(session.cwd):
        return None
    opened = session.open_data_store(CACHE_NAME)
    return None if opened is None else ImportCache(*opened)


def _is_py_content_root(path: str, sources: dict[str, SourceFile], cache: ImportCache | None) -> bool:
    is_init, is_root_init = _is_root_init(path, sources)
    if cache is None:
        text = sources[path].text
        has_main = text.startswith("#!") or ("__main__" in text and MAIN_GUARD.search(text) is not None)
        return has_main or (is_root_init and _defines_dunder_all(path, text))
    hit, sig = cache.lookup(path, _decode_flags)
    if hit is not None:
        return hit[0] or (is_root_init and bool(hit[1]))
    loaded = read_with_stat(path)
    text = sources[path].text if loaded is None else loaded[0]
    has_main = text.startswith("#!") or ("__main__" in text and MAIN_GUARD.search(text) is not None)
    has_all = not has_main and is_init and _defines_dunder_all(path, text)
    if loaded is not None:
        cache.record(path, sig, loaded[1], generated=has_main, encoded=[1] if has_all else [])
    return has_main or (is_root_init and has_all)


def matches_py(path: str, by_len: dict[int, set[tuple[str, ...]]]) -> bool:
    if not path.endswith(".py"):
        return False
    parts = path[:-3].split("/")
    if parts and parts[-1] == "__init__":
        parts.pop()
    return any(len(parts) >= size and tuple(parts[-size:]) in suffixes for size, suffixes in by_len.items())


def find_py_content_roots(candidates: list[str], sources: dict[str, SourceFile]) -> set[str]:
    if not candidates:
        return set()
    cache = _open_cache()
    roots = {path for path in candidates if _is_py_content_root(path, sources, cache)}
    if cache is not None:
        cache.save()
    return roots
