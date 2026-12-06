from collections import defaultdict

from pristine.files.classification import is_generated
from pristine.imports.edges import FileSignature, ImportEdge, ImportReader, SourceFile
from pristine.imports.import_cache import (
    ImportCache,
    ScriptSpec,
    decode_python_imports,
    decode_script_specifiers,
    encode_script_specifiers,
    read_with_stat,
)
from pristine.imports.python_imports import read_all_python_edges
from pristine.imports.python_statements import PythonImport, may_have_imports, python_imports, seed_import_cache
from pristine.imports.repository.files import (
    StatMap,
    expand_repository_files,
    is_kept,
    path_suffix,
    repository_files,
    with_repository_files,
)
from pristine.imports.repository.session import GRAPH_SESSION, ImportGraph, session_read_source
from pristine.imports.script_imports import SCRIPT_SUFFIXES, raw_script_specifiers, read_script_edges

SCRIPT_SUFFIX_SET = frozenset(SCRIPT_SUFFIXES)
GRAPH_SUFFIXES = SCRIPT_SUFFIX_SET | {".py"}


def _extract_python_imports(path: str, text: str) -> list[PythonImport]:
    if not may_have_imports(text):
        return []
    return python_imports(text, tree=GRAPH_SESSION.existing_ast(path, text))


def _read_python_graph_edges(files: list[SourceFile]) -> list[ImportEdge]:
    py_parsed = {file.path: _extract_python_imports(file.path, file.text) for file in files}
    GRAPH_SESSION.remember_imports(py_parsed, {})
    return read_all_python_edges(files, pre_parsed=py_parsed)


def _read_script_graph_edges(files: list[SourceFile]) -> list[ImportEdge]:
    extracted = {file.path: raw_script_specifiers(file.text) for file in files}
    GRAPH_SESSION.remember_imports({}, extracted)
    return read_script_edges(files, pre_extracted=extracted)


FULL_GRAPH_READERS: dict[str, ImportReader] = {
    ".py": _read_python_graph_edges,
    **dict.fromkeys(SCRIPT_SUFFIXES, _read_script_graph_edges),
}


def _seed_session_python_imports(path: str, text: str) -> None:
    if (imports := GRAPH_SESSION.cached_python_imports(path)) is not None:
        seed_import_cache(text, tuple(imports))


def _lazy_python_source(path: str, sig: FileSignature | None) -> SourceFile:
    return SourceFile.lazy(path, on_load_path=_seed_session_python_imports, expected_sig=sig)


def _load_cached_python(
    path: str,
    cache: ImportCache,
    stats: StatMap,
    existing: dict[str, SourceFile | None],
    remembered: dict[str, SourceFile | None],
) -> tuple[SourceFile, list[PythonImport]] | None:
    hit, sig = (
        cache.lookup(path, decode_python_imports, stat_result=stats[path])
        if path in stats
        else cache.lookup(path, decode_python_imports)
    )
    if hit is not None:
        source = None if hit[0] else (existing.get(path) or _lazy_python_source(path, sig))
        remembered[path] = source
        return None if source is None else (source, hit[1])
    if (loaded := read_with_stat(path)) is None:
        remembered[path] = None
        return None
    text, sig_read = loaded
    if is_generated(text):
        cache.record(path, sig, sig_read, generated=True, encoded=[])
        remembered[path] = None
        return None
    imports = _extract_python_imports(path, text)
    encoded: list[object] = [[s.line, s.level, s.module, list(s.names)] for s in imports]
    cache.record(path, sig, sig_read, generated=False, encoded=encoded)
    source = remembered[path] = SourceFile(path, text)
    return source, imports


def _load_cached_script(
    path: str,
    cache: ImportCache,
    stats: StatMap,
    existing: dict[str, SourceFile | None],
    remembered: dict[str, SourceFile | None],
) -> tuple[SourceFile, list[ScriptSpec]] | None:
    hit, sig = (
        cache.lookup(path, decode_script_specifiers, stat_result=stats[path], need_sig=False)
        if path in stats
        else cache.lookup(path, decode_script_specifiers, need_sig=False)
    )
    if hit is not None:
        source = None if hit[0] else (existing.get(path) or SourceFile.lazy(path))
        remembered[path] = source
        return None if source is None else (source, hit[1])
    if (loaded := read_with_stat(path)) is None:
        remembered[path] = None
        return None
    text, sig_read = loaded
    if is_generated(text):
        cache.record(path, sig, sig_read, generated=True, encoded=[])
        remembered[path] = None
        return None
    specs = raw_script_specifiers(text)
    cache.record(path, sig, sig_read, generated=False, encoded=encode_script_specifiers(specs))
    source = remembered[path] = SourceFile(path, text)
    return source, specs


def _build_cached_graph(expanded: list[str], cache: ImportCache, stats: StatMap) -> ImportGraph:
    sources, py_files, py_parsed = dict[str, SourceFile](), list[SourceFile](), dict[str, list[PythonImport]]()
    script_files, script_specs = list[SourceFile](), dict[str, list[ScriptSpec]]()
    existing, remembered = GRAPH_SESSION.existing_sources(), dict[str, SourceFile | None]()
    for path in expanded:
        ext = path_suffix(path)
        if ext == ".py" and (loaded := _load_cached_python(path, cache, stats, existing, remembered)) is not None:
            sources[path], py_parsed[path] = loaded
            py_files.append(loaded[0])
        elif (
            ext in SCRIPT_SUFFIX_SET
            and (sloaded := _load_cached_script(path, cache, stats, existing, remembered)) is not None
        ):
            sources[path], script_specs[path] = sloaded
            script_files.append(sloaded[0])
    GRAPH_SESSION.remember_sources(remembered)
    GRAPH_SESSION.remember_imports(py_parsed, script_specs)
    cache.save()
    edges = [
        *(read_all_python_edges(py_files, pre_parsed=py_parsed) if py_files else ()),
        *(read_script_edges(script_files, pre_extracted=script_specs) if script_files else ()),
    ]
    return sources, edges


def _build_import_graph(paths: list[str]) -> ImportGraph:
    expanded, stats = expand_repository_files(paths, capture_stats=True, suffixes=GRAPH_SUFFIXES)
    if (cache := ImportCache.open()) is not None:
        return _build_cached_graph(expanded, cache, stats)
    by_reader: dict[ImportReader, list[SourceFile]] = defaultdict(list)
    sources: dict[str, SourceFile] = {}
    for path in expanded:
        reader = FULL_GRAPH_READERS.get(path_suffix(path))
        source = None if reader is None else session_read_source(path)
        if reader is not None and source is not None:
            by_reader[reader].append(source)
            sources[path] = source
    edges = [edge for reader, reader_sources in by_reader.items() for edge in reader(reader_sources)]
    return sources, edges


def repository_import_graph(paths: list[str]) -> ImportGraph:
    return GRAPH_SESSION.cached_graph(paths, lambda: _build_import_graph(paths))


__all__ = [
    "FULL_GRAPH_READERS",
    "is_kept",
    "repository_files",
    "repository_import_graph",
    "with_repository_files",
]
