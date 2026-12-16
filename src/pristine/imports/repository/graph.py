from pristine.imports.edges import ImportReader
from pristine.imports.import_cache import ImportCache
from pristine.imports.python_imports import read_all_python_edges
from pristine.imports.repository.files import expand_repository_files
from pristine.imports.repository.session import GRAPH_SESSION, ImportGraph
from pristine.imports.repository.sources import graph_sources
from pristine.imports.script_imports.edges import read_script_edges
from pristine.imports.script_imports.targets import SCRIPT_SUFFIXES

SCRIPT_SUFFIX_SET = frozenset(SCRIPT_SUFFIXES)
GRAPH_SUFFIXES = SCRIPT_SUFFIX_SET | {".py"}
FULL_GRAPH_READERS: dict[str, ImportReader] = {
    ".py": read_all_python_edges,
    **dict.fromkeys(SCRIPT_SUFFIXES, read_script_edges),
}


def _build_import_graph(paths: list[str]) -> ImportGraph:
    expanded, stats = expand_repository_files(paths, capture_stats=True, suffixes=GRAPH_SUFFIXES)
    cache = ImportCache.open()
    remembered, py_parsed, script_specs = graph_sources(expanded, cache, stats)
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
