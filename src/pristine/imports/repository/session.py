import ast
import os
import threading
from collections.abc import Callable, Generator
from contextlib import contextmanager
from pathlib import Path

from pristine.files.classification import is_generated
from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.python_statements import PythonImport, enter_import_cache, exit_import_cache, parse_python_ast
from pristine.imports.script_imports import enter_tsconfig_cache, exit_tsconfig_cache

type ImportGraph = tuple[dict[str, SourceFile], list[ImportEdge]]


def read_source_file(path: str) -> SourceFile | None:
    try:
        with open(path, encoding="utf-8", errors="replace") as handle:
            text = handle.read()
    except OSError:
        return None
    return None if is_generated(text) else SourceFile(path, text)


class GraphSession:
    def __init__(self) -> None:
        self._lock = threading.RLock()
        self._active = 0
        self._cache: dict[tuple[str, tuple[str, ...]], ImportGraph] = {}
        self._files: dict[tuple[Path, str], tuple[str, ...]] = {}
        self._asts: dict[tuple[str, int, int], ast.Module | None] = {}
        self._sources: dict[str, SourceFile | None] = {}
        self._py_imports: dict[str, list[PythonImport]] = {}
        self._script_specs: dict[str, list[tuple[str, int]]] = {}

    def enter(self) -> None:
        with self._lock:
            self._active += 1
            enter_import_cache()
            enter_tsconfig_cache()

    def exit(self) -> None:
        with self._lock:
            self._active = max(0, self._active - 1)
            exit_import_cache()
            exit_tsconfig_cache()
            if self._active == 0:
                self._cache.clear()
                self._files.clear()
                self._asts.clear()
                self._sources.clear()
                self._py_imports.clear()
                self._script_specs.clear()

    def _cached[K, V](self, store: dict[K, V], key: K, compute: Callable[[], V], *, hold_lock: bool = False) -> V:
        with self._lock:
            if not self._active:
                return compute()
            if key in store:
                return store[key]
            if hold_lock:
                value = compute()
                store[key] = value
                return value
        value = compute()
        with self._lock:
            if self._active:
                store[key] = value
        return value

    def cached_files(self, root: Path, current: str, compute: Callable[[], tuple[str, ...]]) -> tuple[str, ...]:
        return self._cached(self._files, (root, current), compute, hold_lock=True)

    def parsed_ast(self, path: str, text: str) -> ast.Module | None:
        return self._cached(self._asts, (path, len(text), hash(text)), lambda: parse_python_ast(text))

    def existing_ast(self, path: str, text: str) -> ast.Module | None:
        with self._lock:
            return self._asts.get((path, len(text), hash(text))) if self._active and self._asts else None

    def read_source(self, path: str) -> SourceFile | None:
        return self._cached(self._sources, path, lambda: read_source_file(path))

    def existing_source(self, path: str) -> SourceFile | None:
        with self._lock:
            return self._sources.get(path) if self._active else None

    def remember_source(self, path: str, source: SourceFile | None) -> None:
        with self._lock:
            if self._active:
                self._sources[path] = source

    def remember_python_imports(self, path: str, imports: list[PythonImport]) -> None:
        with self._lock:
            if self._active:
                self._py_imports[path] = imports

    def cached_python_imports(self, path: str) -> list[PythonImport] | None:
        with self._lock:
            return self._py_imports.get(path) if self._active else None

    def remember_script_specifiers(self, path: str, specs: list[tuple[str, int]]) -> None:
        with self._lock:
            if self._active:
                self._script_specs[path] = specs

    def cached_script_specifiers(self, path: str) -> list[tuple[str, int]] | None:
        with self._lock:
            return self._script_specs.get(path) if self._active else None

    def cached_graph(self, paths: list[str], compute: Callable[[], ImportGraph]) -> ImportGraph:
        key = (os.path.realpath(os.getcwd()), tuple(paths))
        return self._cached(self._cache, key, compute, hold_lock=True)


GRAPH_SESSION = GraphSession()


@contextmanager
def import_graph_session() -> Generator[None]:
    GRAPH_SESSION.enter()
    try:
        yield
    finally:
        GRAPH_SESSION.exit()


def parsed_ast(path: str, text: str) -> ast.Module | None:
    return GRAPH_SESSION.parsed_ast(path, text)


def session_read_source(path: str) -> SourceFile | None:
    return GRAPH_SESSION.read_source(path)


def session_python_imports(path: str) -> list[PythonImport] | None:
    return GRAPH_SESSION.cached_python_imports(path)


def session_script_specifiers(path: str) -> list[tuple[str, int]] | None:
    return GRAPH_SESSION.cached_script_specifiers(path)
