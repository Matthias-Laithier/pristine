import ast
import os
import threading
from collections.abc import Callable, Generator
from contextlib import contextmanager
from dataclasses import dataclass, field
from pathlib import Path

from pristine.files.classification import is_generated
from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.python_statements import PythonImport, enter_import_cache, exit_import_cache, parse_python_ast
from pristine.imports.script_imports import enter_tsconfig_cache, exit_tsconfig_cache

type ImportGraph = tuple[dict[str, SourceFile], list[ImportEdge]]
type StatMap = dict[str, os.stat_result | None]
type ListedFiles = tuple[tuple[str, ...], StatMap]
type ExpandedFiles = tuple[list[str], StatMap]


@dataclass(slots=True)
class RootCaches:
    git_roots: dict[str, str | None] = field(default_factory=dict)
    markers: dict[str, bool] = field(default_factory=dict)
    scope_roots: dict[str, Path | None] = field(default_factory=dict)
    manifest_roots: dict[tuple[str, tuple[str, ...]], str] = field(default_factory=dict)
    real_dirs: dict[str, str] = field(default_factory=dict)

    def clear(self) -> None:
        self.git_roots.clear()
        self.markers.clear()
        self.scope_roots.clear()
        self.manifest_roots.clear()
        self.real_dirs.clear()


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
        self._files: dict[tuple[Path, str, frozenset[str] | None], ListedFiles] = {}
        self._expanded: dict[tuple[str, tuple[str, ...], frozenset[str] | None], ExpandedFiles] = {}
        self._file_stats: StatMap = {}
        self._roots = RootCaches()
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
                self._expanded.clear()
                self._file_stats.clear()
                self._roots.clear()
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

    def cached_files(
        self, root: Path, current: str, suffixes: frozenset[str] | None, compute: Callable[[], ListedFiles]
    ) -> ListedFiles:
        def load() -> ListedFiles:
            files, stats = compute()
            if self._active:
                self._file_stats.update(stats)
            return files, stats

        return self._cached(self._files, (root, current, suffixes), load, hold_lock=True)

    def listed_files(self, root: Path, current: str) -> ListedFiles | None:
        return self._files.get((root, current, None))

    def cached_expanded(
        self,
        current: str,
        paths: tuple[str, ...],
        suffixes: frozenset[str] | None,
        compute: Callable[[], ExpandedFiles],
    ) -> ExpandedFiles:
        return self._cached(self._expanded, (current, paths, suffixes), compute, hold_lock=True)

    def file_stats(self) -> StatMap:
        with self._lock:
            return self._file_stats if self._active else {}

    def root_caches(self) -> RootCaches | None:
        with self._lock:
            return self._roots if self._active else None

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

    def remember_imports(self, py: dict[str, list[PythonImport]], js: dict[str, list[tuple[str, int]]]) -> None:
        with self._lock:
            if self._active:
                self._py_imports.update(py)
                self._script_specs.update(js)

    def remember_source(self, path: str, source: SourceFile | None) -> None:
        with self._lock:
            if self._active:
                self._sources[path] = source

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


def session_file_stats() -> StatMap:
    return GRAPH_SESSION.file_stats()
