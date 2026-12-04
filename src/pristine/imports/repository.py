import os
import threading
from collections import defaultdict
from collections.abc import Generator
from contextlib import contextmanager
from functools import lru_cache
from pathlib import Path, PurePath

from pristine.contract import ContractError, contract_relative, load_contract
from pristine.files.classification import is_generated
from pristine.files.discovery import is_excluded, relative_to
from pristine.files.path_roles import is_cache, is_vendored
from pristine.imports.edges import ImportEdge, ImportReader, SourceFile
from pristine.imports.python_imports import read_all_python_edges
from pristine.imports.script_imports import read_script_edges
from pristine.services.git import UNIGNORED_FILES, ls_files

GIT_ENTRY = ".git"
PROJECT_MARKERS = ("pristine.toml", "pyproject.toml", "package.json", "Makefile", "Cargo.toml", "go.mod")
FULL_GRAPH_READERS: dict[str, ImportReader] = {
    ".py": read_all_python_edges,
    ".ts": read_script_edges,
    ".tsx": read_script_edges,
    ".js": read_script_edges,
    ".jsx": read_script_edges,
    ".mjs": read_script_edges,
    ".cjs": read_script_edges,
    ".mts": read_script_edges,
    ".cts": read_script_edges,
}

type ImportGraph = tuple[dict[str, SourceFile], list[ImportEdge]]


class _GraphSession:
    def __init__(self) -> None:
        self._lock = threading.RLock()
        self._active = 0
        self._cache: dict[tuple[str, tuple[str, ...]], ImportGraph] = {}
        self._files: dict[tuple[Path, str], tuple[str, ...]] = {}

    def enter(self) -> None:
        with self._lock:
            self._active += 1

    def exit(self) -> None:
        with self._lock:
            self._active = max(0, self._active - 1)
            if self._active == 0:
                self._cache.clear()
                self._files.clear()

    def files_in(self, root: Path, current: str) -> tuple[str, ...]:
        key = (root, current)
        with self._lock:
            if not self._active:
                return _list_repository_files(root, current)
            if key not in self._files:
                self._files[key] = _list_repository_files(root, current)
            return self._files[key]

    def get_or_build(self, paths: list[str]) -> ImportGraph:
        key = (os.path.realpath(os.getcwd()), tuple(paths))
        with self._lock:
            if not self._active:
                return _build_import_graph(paths)
            if key not in self._cache:
                self._cache[key] = _build_import_graph(paths)
            return self._cache[key]


_GRAPH_SESSION = _GraphSession()


@contextmanager
def import_graph_session() -> Generator[None]:
    _GRAPH_SESSION.enter()
    try:
        yield
    finally:
        _GRAPH_SESSION.exit()


@lru_cache(maxsize=512)
def repository_root(directory: Path) -> Path | None:
    if (directory / GIT_ENTRY).exists():
        return directory
    return None if directory.parent == directory else repository_root(directory.parent)


def _has_project_marker(directory: Path) -> bool:
    return any((directory / marker).is_file() for marker in PROJECT_MARKERS)


@lru_cache(maxsize=512)
def project_scope_root(directory: Path) -> Path | None:
    git_root = repository_root(directory)
    if git_root is None or _has_project_marker(git_root):
        return git_root
    outermost: Path | None = None
    current = directory
    while current not in {git_root, current.parent}:
        if _has_project_marker(current):
            outermost = current
        current = current.parent
    return outermost or git_root


@lru_cache(maxsize=512)
def _manifest_root_for_dir(directory: Path, manifests: tuple[str, ...]) -> str:
    if any((directory / name).is_file() for name in manifests):
        return directory.as_posix()
    if (directory / GIT_ENTRY).exists() or directory.parent == directory:
        return directory.as_posix()
    return _manifest_root_for_dir(directory.parent, manifests)


def nearest_manifest_root(path: str, manifests: tuple[str, ...] = ("pyproject.toml",)) -> str:
    return _manifest_root_for_dir(Path(path).resolve().parent, manifests)


def is_kept(name: str) -> bool:
    return not is_vendored(PurePath(name)) and not is_cache(PurePath(name))


def _list_repository_files(root: Path, current: str) -> tuple[str, ...]:
    listed, resolved_root = root.as_posix(), root.resolve().as_posix()
    names = (name for name in ls_files(root, *UNIGNORED_FILES) or [] if os.path.isfile(f"{listed}/{name}"))
    return tuple(relative_to(f"{resolved_root}/{name}", current) for name in names if is_kept(name))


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
        expanded = [file for file in expanded if not is_excluded(contract_relative(file, root_dir), excludes)]
    return sorted({*paths, *expanded})


def _read_source(path: str) -> SourceFile | None:
    try:
        text = Path(path).read_text(errors="replace")
    except OSError:
        return None
    return None if is_generated(text) else SourceFile(path, text)


def _build_import_graph(paths: list[str]) -> ImportGraph:
    expanded = with_repository_files(paths)
    by_reader: dict[ImportReader, list[SourceFile]] = defaultdict(list)
    sources: dict[str, SourceFile] = {}
    for path in expanded:
        reader = FULL_GRAPH_READERS.get(PurePath(path).suffix)
        source = None if reader is None else _read_source(path)
        if reader is not None and source is not None:
            by_reader[reader].append(source)
            sources[path] = source
    edges = [edge for reader, reader_sources in by_reader.items() for edge in reader(reader_sources)]
    return sources, edges


def repository_import_graph(paths: list[str]) -> ImportGraph:
    return _GRAPH_SESSION.get_or_build(paths)
