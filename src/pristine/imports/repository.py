import ast
import os
import threading
from collections import defaultdict
from collections.abc import Callable, Generator
from contextlib import contextmanager
from pathlib import Path

from pristine.contract import ContractError, contract_relative, load_contract
from pristine.files.classification import is_generated
from pristine.files.discovery import IGNORED_DIRECTORY_NAMES, exclude_matcher
from pristine.imports.edges import ImportEdge, ImportReader, SourceFile
from pristine.imports.python_imports import read_all_python_edges
from pristine.imports.python_statements import enter_import_cache, exit_import_cache, parse_python_ast
from pristine.imports.roots import nearest_manifest_root, project_scope_root, repository_root
from pristine.imports.script_imports import (
    SCRIPT_SUFFIXES,
    enter_tsconfig_cache,
    exit_tsconfig_cache,
    read_script_edges,
)
from pristine.services.git import UNIGNORED_FILES, ls_files

type ImportGraph = tuple[dict[str, SourceFile], list[ImportEdge]]


class _GraphSession:
    def __init__(self) -> None:
        self._lock = threading.RLock()
        self._active = 0
        self._cache: dict[tuple[str, tuple[str, ...]], ImportGraph] = {}
        self._files: dict[tuple[Path, str], tuple[str, ...]] = {}
        self._asts: dict[tuple[str, int, int], ast.Module | None] = {}
        self._sources: dict[str, SourceFile | None] = {}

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

    def files_in(self, root: Path, current: str) -> tuple[str, ...]:
        return self._cached(self._files, (root, current), lambda: _list_repository_files(root, current), hold_lock=True)

    def parsed_ast(self, path: str, text: str) -> ast.Module | None:
        return self._cached(self._asts, (path, len(text), hash(text)), lambda: parse_python_ast(text))

    def read_source(self, path: str) -> SourceFile | None:
        return self._cached(self._sources, path, lambda: _read_source(path))

    def get_or_build(self, paths: list[str]) -> ImportGraph:
        key = (os.path.realpath(os.getcwd()), tuple(paths))
        return self._cached(self._cache, key, lambda: _build_import_graph(paths), hold_lock=True)


_GRAPH_SESSION = _GraphSession()


@contextmanager
def import_graph_session() -> Generator[None]:
    _GRAPH_SESSION.enter()
    try:
        yield
    finally:
        _GRAPH_SESSION.exit()


def parsed_ast(path: str, text: str) -> ast.Module | None:
    return _GRAPH_SESSION.parsed_ast(path, text)


def session_read_source(path: str) -> SourceFile | None:
    return _GRAPH_SESSION.read_source(path)


def _read_python_graph_edges(files: list[SourceFile]) -> list[ImportEdge]:
    return read_all_python_edges(files, parse=parsed_ast)


FULL_GRAPH_READERS: dict[str, ImportReader] = {
    ".py": _read_python_graph_edges,
    **dict.fromkeys(SCRIPT_SUFFIXES, read_script_edges),
}


def is_kept(name: str) -> bool:
    return "/" not in name or IGNORED_DIRECTORY_NAMES.isdisjoint(name.split("/")[:-1])


def _list_repository_files(root: Path, current: str) -> tuple[str, ...]:
    listed, resolved_root = root.as_posix(), root.resolve().as_posix()
    prefix = current.rstrip("/") + "/"
    return tuple(
        "." if (resolved := f"{resolved_root}/{name}") == current else resolved.removeprefix(prefix)
        for name in ls_files(root, *UNIGNORED_FILES) or ()
        if is_kept(name) and os.path.isfile(f"{listed}/{name}")
    )


def repository_files(root: Path, current: str) -> tuple[str, ...]:
    return _GRAPH_SESSION.files_in(root, current)


def _contract_excludes(paths: list[str]) -> tuple[list[str], str | None]:
    anchor = next((Path(path) for path in paths if Path(path).exists()), Path("."))
    try:
        contract = load_contract(anchor)
    except ContractError:
        return [], None
    return list(contract.exclude), contract.root_dir


def with_repository_files(paths: list[str]) -> list[str]:
    current = os.path.realpath(os.getcwd())
    directories = {os.path.dirname(os.path.join(current, path)) for path in paths}
    roots = {project_scope_root(Path(directory)) for directory in directories}
    expanded = [file for root in roots if root is not None for file in repository_files(root, current)]
    excludes, root_dir = _contract_excludes(paths)
    if excludes:
        matched = exclude_matcher(excludes)
        expanded = [
            file for file in expanded if not matched(file if root_dir is None else contract_relative(file, root_dir))
        ]
    return sorted({*paths, *expanded})


def _read_source(path: str) -> SourceFile | None:
    try:
        with open(path, encoding="utf-8", errors="replace") as handle:
            text = handle.read()
    except OSError:
        return None
    return None if is_generated(text) else SourceFile(path, text)


def _build_import_graph(paths: list[str]) -> ImportGraph:
    expanded = with_repository_files(paths)
    by_reader: dict[ImportReader, list[SourceFile]] = defaultdict(list)
    sources: dict[str, SourceFile] = {}
    for path in expanded:
        reader = FULL_GRAPH_READERS.get(os.path.splitext(path)[1])
        source = None if reader is None else session_read_source(path)
        if reader is not None and source is not None:
            by_reader[reader].append(source)
            sources[path] = source
    edges = [edge for reader, reader_sources in by_reader.items() for edge in reader(reader_sources)]
    return sources, edges


def repository_import_graph(paths: list[str]) -> ImportGraph:
    return _GRAPH_SESSION.get_or_build(paths)


__all__ = [
    "FULL_GRAPH_READERS",
    "ImportGraph",
    "import_graph_session",
    "is_kept",
    "nearest_manifest_root",
    "parsed_ast",
    "project_scope_root",
    "repository_files",
    "repository_import_graph",
    "repository_root",
    "session_read_source",
    "with_repository_files",
]
