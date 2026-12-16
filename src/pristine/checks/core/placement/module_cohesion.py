import ast
from collections import defaultdict
from os.path import dirname

from pristine.checks.core.placement.clusters.cluster_graph import (
    MIN_CLUSTER_SIZE,
    compact_clusters,
    connected_clusters,
    disjoint_group_count,
    link_all,
)
from pristine.checks.core.placement.clusters.script_clusters import script_clusters
from pristine.checks.core.readability.function_clones import check as clones_check
from pristine.checks.definitions import PathCheck
from pristine.imports.barrels import SCRIPT_INDEX_NAMES, is_pure_barrel_source
from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.import_cache import ImportCache
from pristine.imports.repository import graph as repository_graph
from pristine.imports.repository import imported_symbols
from pristine.imports.repository import session as repository_session
from pristine.imports.script_imports import specifiers, targets
from pristine.reports.findings import Finding, Severity
from pristine.reports.outcomes import CohesionFacts, cohesion_import_names, worker_cohesion

CHECK_ID, CACHE_NAME, MIN_PUBLIC, ERROR_CLUSTERS = "STR-19", "cohesion-v2", 4, 3
DEF_NODES = (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)


def _assigned_names(stmt: ast.stmt) -> list[str]:
    if isinstance(stmt, DEF_NODES):
        return [stmt.name]
    if isinstance(stmt, ast.Assign):
        return [t.id for t in stmt.targets if isinstance(t, ast.Name)]
    target = stmt.target if isinstance(stmt, ast.AnnAssign) else stmt.name if isinstance(stmt, ast.TypeAlias) else None
    return [target.id] if isinstance(target, ast.Name) else []


def _python_clusters(module: ast.Module | None) -> str:
    if module is None:
        return ""
    public = {s.name for s in module.body if isinstance(s, DEF_NODES) and not s.name.startswith("_")}
    if len(public) < MIN_PUBLIC:
        return ""
    decls = [(stmt, names) for stmt in module.body if (names := _assigned_names(stmt))]
    declared, neighbors = {n for _, ns in decls for n in ns}, defaultdict[str, set[str]](set)
    for stmt, names in decls:
        refs = {node.id for node in ast.walk(stmt) if isinstance(node, ast.Name) and node.id in declared}
        for name in names:
            link_all(neighbors, name, refs - {name})
    return compact_clusters(public, neighbors)


def _excluded(path: str) -> bool:
    directory, _, name = path.rpartition("/")
    return name in SCRIPT_INDEX_NAMES or clones_check.is_test_directory(directory) or clones_check.is_test_name(name)


def worker_facts(path: str, text: str, tree: ast.Module | None, specs: list[tuple[str, int]]) -> CohesionFacts | None:
    if _excluded(path):
        return None
    if path.endswith(".py") and not path.endswith("__init__.py"):
        return _python_clusters(tree), ""
    if path.endswith(targets.SCRIPT_SUFFIXES) and not path.endswith(".d.ts"):
        return script_clusters(text, MIN_PUBLIC), specifiers.encode_script_named_imports(text, specs)
    return None


def _cluster_sets(clusters: list[list[str]]) -> dict[str, set[str]]:
    connected = {name: {cluster[0]} for cluster in clusters for name in cluster}
    for cluster in clusters:
        connected[cluster[0]].update(cluster)
    return connected


def _group_count(by_name: dict[str, int], connected: dict[str, set[str]], consumers: dict[str, set[str]]) -> int:
    return disjoint_group_count(
        used
        for group in connected_clusters(set(by_name), connected)
        if len(group) >= MIN_CLUSTER_SIZE and (used := set().union(*(consumers[name] for name in group)))
    )


def _module_finding(
    path: str,
    encoded: str,
    incoming: list[ImportEdge],
    reader: imported_symbols.ImportedSymbolReader,
    dirs: dict[str, str],
) -> Finding | None:
    clusters = [part.split(",") for part in encoded.split("|")]
    by_name = dict.fromkeys((name for cluster in clusters for name in cluster), 0)
    connected = _cluster_sets(clusters)
    roots, consumers = dict[str, str](), defaultdict[str, set[str]](set)
    is_py, stem = path.endswith(".py"), path.rsplit("/", 1)[-1].removesuffix(".py")
    for edge in incoming:
        src, line = edge.source, edge.line
        if is_py or (table := reader.script_encoded.get(src)) is None:
            names = reader.names_at(src, line, by_name, is_py=is_py, stem=stem)
        else:
            names = cohesion_import_names(table, line, by_name)
        if names is None:
            return None
        if names:
            first = roots.setdefault(src, names[0])
            link_all(connected, first, set(names) - {first})
            consumers[first].add(dirs[src])
    groups = _group_count(by_name, connected, consumers)
    msg = f"module '{path}' holds {groups} unrelated symbol groups used by disjoint directories; split into focused modules"
    severity = Severity.ERROR if groups >= ERROR_CLUSTERS else Severity.WARNING
    return Finding(path, 1, CHECK_ID, severity, msg) if groups >= MIN_CLUSTER_SIZE else None


def _incoming_edges(sources: dict[str, SourceFile], edges: list[ImportEdge]) -> dict[str, list[ImportEdge]]:
    used = {edge.source for edge in edges if edge.source != edge.target}
    eligible = {path for path in used if not _excluded(path) and not is_pure_barrel_source(sources[path])}
    incoming = defaultdict[str, list[ImportEdge]](list)
    for edge in (e for e in edges if e.source != e.target and e.source in eligible):
        incoming[edge.target].append(edge)
    return incoming


def check_module_cohesion(paths: list[str]) -> list[Finding]:
    sources, edges = repository_graph.repository_import_graph(paths)
    incoming = _incoming_edges(sources, edges)
    dir_of = {path: dirname(path) or "." for path in sources}
    cache, findings = ImportCache.open(CACHE_NAME), list[Finding]()
    reader = imported_symbols.ImportedSymbolReader(sources, cache)
    clusters: dict[str, str] = {}
    for path, facts, sig in worker_cohesion():
        clusters[path], reader.script_encoded[path] = facts
        if cache is not None and sig is not None:
            cache.record(path, sig, sig, generated=False, encoded=list(facts))
    checked = {path for path in paths if not path.endswith(("__init__.py", ".d.ts")) and not _excluded(path)}
    for p, inc in incoming.items():
        if p not in checked or len(inc) < MIN_CLUSTER_SIZE or _one_directory(inc, dir_of):
            continue
        enc = clusters[p] if p in clusters else reader.slot_value(p, 0, lambda text, path=p: _disk_clusters(path, text))
        if enc and (finding := _module_finding(p, enc, inc, reader, dir_of)) is not None:
            findings.append(finding)
    if cache is not None:
        cache.save()
    return sorted(findings, key=lambda f: f.path)


def _one_directory(edges: list[ImportEdge], dirs: dict[str, str]) -> bool:
    first = dirs[edges[0].source]
    return all(dirs[edge.source] == first for edge in edges)


def has_python_declarations(path: str, text: str) -> bool:
    return path.endswith(".py") and text.count("def ") + text.count("class ") >= MIN_PUBLIC


def _disk_clusters(path: str, text: str) -> str:
    if not path.endswith(".py"):
        return script_clusters(text, MIN_PUBLIC)
    return _python_clusters(repository_session.parsed_ast(path, text)) if has_python_declarations(path, text) else ""


CHECK = PathCheck(
    CHECK_ID,
    "Mixed-Concern Modules",
    "Production modules with 4+ public top-level symbols whose intra-file and co-import graph splits into "
    "2+ multi-symbol clusters consumed by disjoint directories (warning for 2 groups, error for 3+).",
    check_module_cohesion,
)
