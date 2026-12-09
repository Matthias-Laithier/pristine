import os
from collections.abc import Callable
from typing import NamedTuple

from pristine.files.classification import is_generated
from pristine.files.paths import discovered_file_stats
from pristine.imports.edges import FileSignature, ImportReader, SourceFile
from pristine.imports.import_cache import (
    ImportCache,
    ScriptSpec,
    decode_python_imports,
    decode_script_specifiers,
    encode_script_specifiers,
    read_with_stat,
    stat_signature,
)
from pristine.imports.python_imports import read_all_python_edges
from pristine.imports.python_statements import PythonImport, may_have_imports, python_imports, seed_import_cache
from pristine.imports.repository.files import (
    StatMap,
    expand_repository_files,
    is_kept,
    repository_files,
    with_repository_files,
)
from pristine.imports.repository.session import GRAPH_SESSION, ImportGraph, session_read_source
from pristine.imports.script_imports.edges import SCRIPT_SUFFIXES, raw_script_specifiers, read_script_edges
from pristine.reports.outcomes import Checked, Outcome
lazy from pristine.reports import outcomes

SCRIPT_SUFFIX_SET = frozenset(SCRIPT_SUFFIXES)
GRAPH_SUFFIXES = SCRIPT_SUFFIX_SET | {".py"}
EXTENDED_PYTHON_IMPORT_FIELDS = 6
FULL_GRAPH_READERS: dict[str, ImportReader] = {
    ".py": read_all_python_edges,
    **dict.fromkeys(SCRIPT_SUFFIXES, read_script_edges),
}


class _FileReader[T](NamedTuple):
    extract: Callable[[str, str], list[T]]
    decode: Callable[[object], list[T] | None]
    encode: Callable[[list[T]], list[object]]
    lazy_source: Callable[[str, FileSignature | None], SourceFile]
    need_sig: bool = True


def _extract_python_imports(path: str, text: str) -> list[PythonImport]:
    if not may_have_imports(text):
        return []
    return python_imports(text, tree=GRAPH_SESSION.existing_ast(path, text))


def _seed_session_python_imports(path: str, text: str) -> None:
    if (imports := GRAPH_SESSION.cached_python_imports(path)) is not None:
        seed_import_cache(text, tuple(imports))


def _lazy_python_source(path: str, sig: FileSignature | None) -> SourceFile:
    return SourceFile.lazy(
        path, on_load_path=_seed_session_python_imports if sig is not None else None, expected_sig=sig
    )


def _encode_python_imports(imports: list[PythonImport]) -> list[object]:
    return [[s.line, s.level, s.module, list(s.names)] for s in imports]


def _load_cached[T](
    path: str, reader: _FileReader[T], cache: ImportCache, stats: StatMap, existing: SourceFile | None
) -> tuple[SourceFile, list[T]] | None:
    hit, sig = (
        cache.lookup(path, reader.decode, need_sig=reader.need_sig, stat_result=stats[path])
        if path in stats
        else cache.lookup(path, reader.decode, need_sig=reader.need_sig)
    )
    if hit is not None:
        return None if hit[0] else (existing or reader.lazy_source(path, sig), hit[1])
    if (loaded := read_with_stat(path)) is None:
        return None
    text, sig_read = loaded
    if is_generated(text):
        cache.record(path, sig, sig_read, generated=True, encoded=[])
        return None
    imports = reader.extract(path, text)
    cache.record(path, sig, sig_read, generated=False, encoded=reader.encode(imports))
    return SourceFile(path, text), imports


def _load_graph_file[T](
    path: str,
    reader: _FileReader[T],
    extracted: list[T] | None,
    cache: ImportCache | None,
    stats: StatMap,
    worker_meta: os.stat_result | None,
    existing: SourceFile | None,
) -> tuple[SourceFile, list[T]] | None:
    if extracted is not None:
        sig = None if worker_meta is None else stat_signature(worker_meta)
        if cache is not None and sig is not None:
            cache.record(path, sig, sig, generated=False, encoded=reader.encode(extracted))
        return existing or reader.lazy_source(path, sig), extracted
    if cache is not None:
        return _load_cached(path, reader, cache, stats, existing)
    source = existing or session_read_source(path)
    return None if source is None else (source, reader.extract(path, source.text))


def _worker_python(outcome: Checked | None) -> list[PythonImport] | None:
    rows = getattr(outcome, "py_imports", None)
    if rows is None:
        return None
    return [
        PythonImport(row[2], row[3], row[0] or "", row[1])
        if len(row) == EXTENDED_PYTHON_IMPORT_FIELDS
        else PythonImport(*row)
        for row in rows
    ]


def _worker_script(outcome: Checked | None) -> list[ScriptSpec] | None:
    specs = getattr(outcome, "script_specs", None)
    return list(specs) if specs is not None else None


def _pending_outcomes() -> dict[str, Outcome]:
    pending = getattr(outcomes, "pending_worker_outcomes", None)
    fresh = pending() if pending is not None else None
    return dict[str, Outcome](fresh) if isinstance(fresh, dict) else {}


def _worker_stat_lookup() -> Callable[[str], os.stat_result | None]:
    stats = discovered_file_stats()
    prefix = os.getcwd().rstrip("/") + "/"
    if stats is None:
        return lambda _path: None
    return lambda path: stats.get(path if path.startswith("/") else prefix + path)


def _script_reader() -> _FileReader[ScriptSpec]:
    return _FileReader(
        lambda _p, t: raw_script_specifiers(t),
        decode_script_specifiers,
        encode_script_specifiers,
        lambda path, _sig: SourceFile.lazy(path),
        need_sig=False,
    )


def _graph_sources(
    expanded: list[str], cache: ImportCache | None, stats: StatMap
) -> tuple[dict[str, SourceFile | None], dict[str, list[PythonImport]], dict[str, list[ScriptSpec]]]:
    python = _FileReader(_extract_python_imports, decode_python_imports, _encode_python_imports, _lazy_python_source)
    script = _script_reader()
    workers, worker_stat = _pending_outcomes(), _worker_stat_lookup()
    py_parsed, script_specs = dict[str, list[PythonImport]](), dict[str, list[ScriptSpec]]()
    existing, sources = GRAPH_SESSION.existing_sources(), dict[str, SourceFile | None]()
    for path in expanded:
        outcome = workers.get(path)
        checked = outcome if isinstance(outcome, Checked) and outcome.reads is not None else None
        meta = worker_stat(path) if checked is not None else None
        prior = existing.get(path)
        is_python = path.endswith(".py")
        py = _load_graph_file(path, python, _worker_python(checked), cache, stats, meta, prior) if is_python else None
        if py is not None:
            sources[path], py_parsed[path] = py
            continue
        if is_python:
            sources[path] = None
            continue
        js = _load_graph_file(path, script, _worker_script(checked), cache, stats, meta, prior)
        sources[path] = None if js is None else js[0]
        if js is not None:
            script_specs[path] = js[1]
    return sources, py_parsed, script_specs


def _build_import_graph(paths: list[str]) -> ImportGraph:
    expanded, stats = expand_repository_files(paths, capture_stats=True, suffixes=GRAPH_SUFFIXES)
    cache = ImportCache.open()
    remembered, py_parsed, script_specs = _graph_sources(expanded, cache, stats)
    GRAPH_SESSION.remember_sources(remembered)
    GRAPH_SESSION.remember_imports(py_parsed, script_specs)
    if cache is not None:
        cache.save()
    sources = {path: source for path, source in remembered.items() if source is not None}
    py_files = [sources[path] for path in py_parsed]
    script_files = [sources[path] for path in script_specs]
    return sources, [
        *(read_all_python_edges(py_files, pre_parsed=py_parsed) if py_files else ()),
        *(read_script_edges(script_files, pre_extracted=script_specs) if script_files else ()),
    ]


def repository_import_graph(paths: list[str]) -> ImportGraph:
    return GRAPH_SESSION.cached_graph(paths, lambda: _build_import_graph(paths))


__all__ = ["FULL_GRAPH_READERS", "is_kept", "repository_files", "repository_import_graph", "with_repository_files"]
