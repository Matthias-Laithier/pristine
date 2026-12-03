import os
from collections import defaultdict
from functools import cache
from pathlib import Path, PurePath

from pristine.files.classification import is_generated
from pristine.files.discovery import relative_to
from pristine.files.path_roles import is_cache, is_vendored
from pristine.imports.edges import ImportEdge, ImportReader, SourceFile
from pristine.imports.python_imports import read_all_python_edges
from pristine.imports.script_imports import read_script_edges
from pristine.services.git import UNIGNORED_FILES, ls_files

GIT_ENTRY = ".git"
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


@cache
def repository_root(directory: Path) -> Path | None:
    if (directory / GIT_ENTRY).exists():
        return directory
    return None if directory.parent == directory else repository_root(directory.parent)


def is_kept(name: str) -> bool:
    return not is_vendored(PurePath(name)) and not is_cache(PurePath(name))


@cache
def repository_files(root: Path, current: str) -> tuple[str, ...]:
    listed, resolved_root = root.as_posix(), root.resolve().as_posix()
    names = (name for name in ls_files(root, *UNIGNORED_FILES) or [] if os.path.isfile(f"{listed}/{name}"))
    return tuple(relative_to(f"{resolved_root}/{name}", current) for name in names if is_kept(name))


def with_repository_files(paths: list[str]) -> list[str]:
    current = os.getcwd()
    directories = {os.path.dirname(os.path.join(current, path)) for path in paths}
    roots = {repository_root(Path(directory)) for directory in directories}
    expanded = [file for root in roots if root is not None for file in repository_files(root, current)]
    return sorted({*paths, *expanded})


def _read_source(path: str) -> SourceFile | None:
    try:
        text = Path(path).read_text(errors="replace")
    except OSError:
        return None
    return None if is_generated(text) else SourceFile(path, text)


def repository_import_graph(paths: list[str]) -> tuple[dict[str, SourceFile], list[ImportEdge]]:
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
