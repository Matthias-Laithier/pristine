import os
from collections import defaultdict
from pathlib import Path

from pristine.contract import ContractError, contract_relative, load_contract
from pristine.files.classification import is_generated
from pristine.files.discovery import IGNORED_DIRECTORY_NAMES, exclude_matcher
from pristine.imports.edges import FileSignature, ImportEdge, ImportReader, SourceFile
from pristine.imports.import_cache import (
    ImportCache,
    ScriptSpec,
    decode_python_imports,
    decode_script_specifiers,
    read_with_stat,
)
from pristine.imports.python_imports import read_all_python_edges
from pristine.imports.python_statements import PythonImport, may_have_imports, python_imports, seed_import_cache
from pristine.imports.repository.roots import project_scope_root
from pristine.imports.repository.session import GRAPH_SESSION, ImportGraph, parsed_ast, session_read_source
from pristine.imports.script_imports import SCRIPT_SUFFIXES, raw_script_specifiers, read_script_edges
from pristine.services.git import UNIGNORED_FILES, ls_files

SCRIPT_SUFFIX_SET = frozenset(SCRIPT_SUFFIXES)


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
    return GRAPH_SESSION.cached_files(root, current, lambda: _list_repository_files(root, current))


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


def _extract_python_imports(path: str, text: str) -> list[PythonImport]:
    if not may_have_imports(text):
        return []
    tree = parsed_ast(path, text)
    return [] if tree is None else python_imports(text, tree=tree)


def _lazy_python_source(path: str, imports: list[PythonImport], sig: FileSignature | None) -> SourceFile:
    frozen = tuple(imports)
    return SourceFile.lazy(path, on_load=lambda text: seed_import_cache(text, frozen), expected_sig=sig)


def _load_cached_python(path: str, cache: ImportCache) -> tuple[SourceFile, list[PythonImport]] | None:
    hit, sig = cache.lookup(path, decode_python_imports)
    if hit is not None:
        if hit[0]:
            GRAPH_SESSION.remember_source(path, None)
            return None
        source = GRAPH_SESSION.existing_source(path) or _lazy_python_source(path, hit[1], sig)
        GRAPH_SESSION.remember_source(path, source)
        GRAPH_SESSION.remember_python_imports(path, hit[1])
        return source, hit[1]
    if (loaded := read_with_stat(path)) is None:
        GRAPH_SESSION.remember_source(path, None)
        return None
    text, sig_read = loaded
    if is_generated(text):
        cache.record(path, sig, sig_read, generated=True, encoded=[])
        GRAPH_SESSION.remember_source(path, None)
        return None
    imports = _extract_python_imports(path, text)
    encoded: list[list[object]] = [[s.line, s.level, s.module, list(s.names)] for s in imports]
    cache.record(path, sig, sig_read, generated=False, encoded=encoded)
    source = SourceFile(path, text)
    GRAPH_SESSION.remember_source(path, source)
    GRAPH_SESSION.remember_python_imports(path, imports)
    return source, imports


def _load_cached_script(path: str, cache: ImportCache) -> tuple[SourceFile, list[ScriptSpec]] | None:
    hit, sig = cache.lookup(path, decode_script_specifiers)
    if hit is not None:
        if hit[0]:
            GRAPH_SESSION.remember_source(path, None)
            return None
        source = GRAPH_SESSION.existing_source(path) or SourceFile.lazy(path)
        GRAPH_SESSION.remember_source(path, source)
        return source, hit[1]
    if (loaded := read_with_stat(path)) is None:
        GRAPH_SESSION.remember_source(path, None)
        return None
    text, sig_read = loaded
    if is_generated(text):
        cache.record(path, sig, sig_read, generated=True, encoded=[])
        GRAPH_SESSION.remember_source(path, None)
        return None
    specs = raw_script_specifiers(text)
    cache.record(path, sig, sig_read, generated=False, encoded=[[spec, line] for spec, line in specs])
    source = SourceFile(path, text)
    GRAPH_SESSION.remember_source(path, source)
    return source, specs


def _build_cached_graph(expanded: list[str], cache: ImportCache) -> ImportGraph:
    sources, py_files, py_parsed = dict[str, SourceFile](), list[SourceFile](), dict[str, list[PythonImport]]()
    script_files, script_specs = list[SourceFile](), dict[str, list[ScriptSpec]]()
    for path in expanded:
        ext = os.path.splitext(path)[1]
        if ext == ".py" and (loaded := _load_cached_python(path, cache)) is not None:
            sources[path], py_parsed[path] = loaded
            py_files.append(loaded[0])
        elif ext in SCRIPT_SUFFIX_SET and (sloaded := _load_cached_script(path, cache)) is not None:
            sources[path], script_specs[path] = sloaded
            script_files.append(sloaded[0])
    cache.save()
    edges = [
        *(read_all_python_edges(py_files, parse=parsed_ast, pre_parsed=py_parsed) if py_files else ()),
        *(read_script_edges(script_files, pre_extracted=script_specs) if script_files else ()),
    ]
    return sources, edges


def _build_import_graph(paths: list[str]) -> ImportGraph:
    expanded = with_repository_files(paths)
    if (cache := ImportCache.open()) is not None:
        return _build_cached_graph(expanded, cache)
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
    return GRAPH_SESSION.cached_graph(paths, lambda: _build_import_graph(paths))
