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
from pristine.imports.script_imports.tsconfig import enter_tsconfig_cache, exit_tsconfig_cache

type ImportGraph = tuple[dict[str, SourceFile], list[ImportEdge]]
type StatMap = dict[str, os.stat_result | None]
type ListedFiles = tuple[tuple[str, ...], StatMap]
type ExpandedFiles = tuple[list[str], StatMap]
MAX_CACHED_ASTS = 64


@dataclass(slots=True)
class RootCaches:
    git_roots: dict[str, str | None] = field(default_factory=dict)
    markers: dict[str, bool] = field(default_factory=dict)
    scope_roots: dict[str, Path | None] = field(default_factory=dict)
    manifest_roots: dict[tuple[str, tuple[str, ...]], str] = field(default_factory=dict)
    real_dirs: dict[str, str] = field(default_factory=dict)

    def clear(self) -> None:
        for store in (self.git_roots, self.markers, self.scope_roots, self.manifest_roots, self.real_dirs):
            store.clear()


def read_source_file(path: str) -> SourceFile | None:
    try:
        with open(path, encoding="utf-8", errors="replace") as handle:
            text = handle.read()
    except OSError:
        return None
    return None if is_generated(text) else SourceFile(path, text)


class GraphSession:
    def __init__(self) -> None:
        self._lock, self._active, self._roots = threading.RLock(), 0, RootCaches()
        self._cache: dict[tuple[str, tuple[str, ...]], ImportGraph] = {}
        self._files: dict[tuple[Path, str, frozenset[str] | None], ListedFiles] = {}
        self._expanded: dict[tuple[str, tuple[str, ...], frozenset[str] | None], ExpandedFiles] = {}
        self._file_stats: StatMap = {}
        self._asts: dict[tuple[str, int, int], ast.Module | None] = {}
        self._sources: dict[str, SourceFile | None] = {}
        self._py_imports: dict[str, list[PythonImport]] = {}
        self._script_specs: dict[str, list[tuple[str, int]]] = {}

    def enter(self) -> None:
        with self._lock:
            self._active += 1
            enter_import_cache()
            enter_tsconfig_cache(self._roots.git_roots)

    def _clear_all(self) -> None:
        self._roots.clear()
        self._cache.clear()
        self._files.clear()
        self._expanded.clear()
        self._file_stats.clear()
        self._asts.clear()
        self._sources.clear()
        self._py_imports.clear()
        self._script_specs.clear()

    def exit(self) -> None:
        with self._lock:
            self._active = max(0, self._active - 1)
            exit_import_cache()
            exit_tsconfig_cache()
            if self._active == 0:
                self._clear_all()

    def _cached[K, V](self, store: dict[K, V], key: K, compute: Callable[[], V], *, hold_lock: bool = False) -> V:
        with self._lock:
            if not self._active:
                return compute()
            if key in store:
                return store[key]
            if hold_lock:
                store[key] = value = compute()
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

    def _store_ast(self, key: tuple[str, int, int], tree: ast.Module | None) -> None:
        if key in self._asts:
            self._asts.pop(key)
        elif len(self._asts) >= MAX_CACHED_ASTS:
            self._asts.pop(next(iter(self._asts)))
        self._asts[key] = tree

    def parsed_ast(self, path: str, text: str) -> ast.Module | None:
        key = (path, len(text), hash(text))
        with self._lock:
            if not self._active:
                return parse_python_ast(text)
            if key in self._asts:
                self._asts[key] = tree = self._asts.pop(key)
                return tree
        tree = parse_python_ast(text)
        with self._lock:
            if self._active:
                self._store_ast(key, tree)
        return tree

    def existing_ast(self, path: str, text: str) -> ast.Module | None:
        with self._lock:
            return self._asts.get((path, len(text), hash(text))) if self._active and self._asts else None

    def read_source(self, path: str) -> SourceFile | None:
        return self._cached(self._sources, path, lambda: read_source_file(path))

    def existing_sources(self) -> dict[str, SourceFile | None]:
        with self._lock:
            return dict(self._sources) if self._active and self._sources else {}

    def remember_imports(self, py: dict[str, list[PythonImport]], js: dict[str, list[tuple[str, int]]]) -> None:
        with self._lock:
            if self._active:
                self._py_imports.update(py)
                self._script_specs.update(js)

    def remember_sources(self, sources: dict[str, SourceFile | None]) -> None:
        with self._lock:
            if self._active:
                self._sources.update(sources)

    def cached_python_imports(self, path: str) -> list[PythonImport] | None:
        with self._lock:
            return self._py_imports.get(path) if self._active else None

    def cached_script_specifiers(self, path: str) -> list[tuple[str, int]] | None:
        with self._lock:
            return self._script_specs.get(path) if self._active else None

    def cached_graph(self, paths: list[str], compute: Callable[[], ImportGraph]) -> ImportGraph:
        return self._cached(self._cache, (os.path.realpath(os.getcwd()), tuple(paths)), compute, hold_lock=True)


GRAPH_SESSION = GraphSession()


@contextmanager
def import_graph_session() -> Generator[None]:
    GRAPH_SESSION.enter()
    try:
        yield
    finally:
        GRAPH_SESSION.exit()


parsed_ast = GRAPH_SESSION.parsed_ast
session_read_source = GRAPH_SESSION.read_source
session_python_imports = GRAPH_SESSION.cached_python_imports
session_script_specifiers = GRAPH_SESSION.cached_script_specifiers
session_file_stats = GRAPH_SESSION.file_stats
