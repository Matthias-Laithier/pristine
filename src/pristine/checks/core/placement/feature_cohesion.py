from collections import defaultdict
from collections.abc import Iterator

from pristine.checks.core.placement.directory_grouping import directory_status, is_fast_test_name
from pristine.checks.core.readability.function_clones import source_path
from pristine.checks.definitions import PathCheck
from pristine.imports.barrels import SCRIPT_INDEX_NAMES, is_pure_barrel
from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.import_cache import ImportCache, read_with_stat
from pristine.imports.repository import StatMap, repository_import_graph, session_file_stats
from pristine.reports.findings import Finding, Severity

__all__ = ["CHECK", "CHECK_ID", "SCRIPT_INDEX_NAMES", "check_feature_cohesion", "is_pure_barrel"]

CHECK_ID, CACHE_NAME, PYTHON_INIT = "STR-12", "feature-barrels-v1", "__init__.py"
MIN_CLUSTER_SIZE, MIN_CLUSTERS, ERROR_CLUSTERS = 2, 2, 3
SUMMARY = "Non-exempt directories holding two or more disconnected multi-file import clusters (excluding pure barrel re-export files), proving separate features live flat in the same folder. Warning for 2 groups, error for 3 or more."


def _flag(raw: object) -> list[int] | None:
    return [raw[0]] if isinstance(raw, list) and len(raw) == 1 and type(raw[0]) is int else None


def _is_init_barrel(path: str, source: SourceFile, cache: ImportCache | None, stats: StatMap) -> bool:
    if cache is None:
        return is_pure_barrel(path, source.text)
    in_stats = path in stats
    raw = cache.raw_hit(path, stats[path]) if in_stats else None
    if isinstance(raw, list) and len(raw) == 1 and type(raw[0]) is int:
        return bool(raw[0])
    hit, sig = cache.lookup(path, _flag, stat_result=stats[path]) if in_stats else cache.lookup(path, _flag)
    if hit is not None:
        return bool(hit[1][0])
    loaded = read_with_stat(path)
    flag = is_pure_barrel(path, source.text if loaded is None else loaded[0])
    if loaded is not None:
        cache.record(path, sig, loaded[1], generated=False, encoded=[int(flag)])
    return flag


def _find_barrels(sources: dict[str, SourceFile]) -> set[str]:
    barrels, inits = set[str](), list[str]()
    for path in sources:
        if (name := path[path.rfind("/") + 1 :]) in SCRIPT_INDEX_NAMES:
            barrels.add(path)
        elif name == PYTHON_INIT:
            inits.append(path)
    if not inits:
        return barrels
    cache, stats = ImportCache.open(CACHE_NAME), session_file_stats()
    barrels.update(p for p in inits if _is_init_barrel(p, sources[p], cache, stats))
    if cache is not None:
        cache.save()
    return barrels


def _outgoing_graph(edges: list[ImportEdge], barrels: set[str]) -> dict[str, list[str]]:
    outgoing: dict[str, list[str]] = defaultdict(list)
    for edge in edges:
        if edge.source != edge.target and edge.source not in barrels and edge.target not in barrels:
            outgoing[edge.source].append(edge.target)
    return outgoing


def _bfs_from(starts: list[str], seen: set[str], graph: dict[str, list[str]], prefix: str) -> None:
    pending, graph_get = list(starts), graph.get
    while pending:
        fresh = [n for n in graph_get(pending.pop(), ()) if n not in seen and (not prefix or n.startswith(prefix))]
        seen.update(fresh)
        pending.extend(fresh)


def _reverse_sub(direct: set[str], sub_seen: set[str], outgoing: dict[str, list[str]]) -> set[str]:
    out_get = outgoing.get
    back = [u for u in sub_seen if (nbrs := out_get(u)) is not None and not direct.isdisjoint(nbrs)]
    if not back:
        return set()
    local_in: dict[str, list[str]] = defaultdict(list)
    for src, dst in ((u, v) for u in sub_seen for v in out_get(u, ()) if v in sub_seen):
        local_in[dst].append(src)
    seen, pending, in_get = set(back), list(back), local_in.get
    while pending:
        fresh = [n for n in in_get(pending.pop(), ()) if n not in seen]
        seen.update(fresh)
        pending.extend(fresh)
    return seen


def _add_active_edges(
    active: set[str], direct: set[str], outgoing: dict[str, list[str]], neighbors: dict[str, set[str]]
) -> None:
    pairs = ((n, t) for n in active for t in outgoing.get(n, ()) if t in active and not (n in direct and t in direct))
    for node, target in pairs:
        neighbors[node].add(target)
        neighbors[target].add(node)


def _seed_file(
    f: str, nbrs: list[str], direct: set[str], prefix: str, neighbors: dict[str, set[str]], sub_starts: list[str]
) -> None:
    for n in nbrs:
        if n in direct:
            neighbors[f].add(n)
            neighbors[n].add(f)
        elif not prefix or n.startswith(prefix):
            sub_starts.append(n)


def _active_neighbors(
    files: list[str], direct: set[str], outgoing: dict[str, list[str]], directory: str
) -> dict[str, set[str]]:
    prefix = "" if directory == "." else f"{directory}/"
    neighbors, sub_starts, out_get = defaultdict[str, set[str]](set), list[str](), outgoing.get
    for f in files:
        if (nbrs := out_get(f)) is not None:
            _seed_file(f, nbrs, direct, prefix, neighbors, sub_starts)
    if not sub_starts:
        return neighbors
    out_seen = direct | set(sub_starts)
    _bfs_from(sub_starts, out_seen, outgoing, prefix)
    if active_sub := _reverse_sub(direct, out_seen - direct, outgoing):
        _add_active_edges(direct | active_sub, direct, outgoing, neighbors)
    return neighbors


def _walk_component(start: str, neighbors: dict[str, set[str]]) -> set[str]:
    component, pending, nbrs_get = {start}, [start], neighbors.get
    while pending:
        if next_nodes := nbrs_get(pending.pop(), set()) - component:
            component.update(next_nodes)
            pending.extend(next_nodes)
    return component


def connected_clusters(direct: set[str], neighbors: dict[str, set[str]]) -> Iterator[set[str]]:
    seen: set[str] = set()
    for file in sorted(direct):
        if file in seen:
            continue
        component = {file} if file not in neighbors else (_walk_component(file, neighbors) & direct)
        seen.update(component)
        yield component


def disjoint_group_count(groups: Iterator[set[str]]) -> int:
    merged: list[set[str]] = []
    for group in groups:
        touching = [other for other in merged if not other.isdisjoint(group)]
        merged = [other for other in merged if other.isdisjoint(group)] + [group.union(*touching)]
    return len(merged)


def _directory_finding(
    directory: str, files: list[str], outgoing: dict[str, list[str]], checked: set[str]
) -> Finding | None:
    neighbors = _active_neighbors(files, set(files), outgoing, directory)
    if len(neighbors) < MIN_CLUSTER_SIZE * MIN_CLUSTERS:
        return None
    if len(connected := {f for f in files if f in neighbors}) < MIN_CLUSTER_SIZE * MIN_CLUSTERS:
        return None
    clusters = [sorted(c) for c in connected_clusters(connected, neighbors) if len(c) >= MIN_CLUSTER_SIZE]
    if len(clusters) < MIN_CLUSTERS:
        return None
    groups = ", ".join(f"({', '.join(p[p.rfind('/') + 1 :] for p in cluster)})" for cluster in clusters)
    sev = Severity.ERROR if len(clusters) >= ERROR_CLUSTERS else Severity.WARNING
    msg = f"directory '{directory}' holds {len(clusters)} disconnected feature groups {groups}; move each feature into its own subdirectory"
    return Finding(min(path for path in files if path in checked), 1, CHECK_ID, sev, msg)


def _candidate_dirs(sources: dict[str, SourceFile], barrels: set[str], checked: set[str]) -> dict[str, list[str]]:
    by_dir, checked_dirs = defaultdict[str, list[str]](list), set[str]()
    for path in sources:
        if path in barrels:
            continue
        weird = "//" in path or "/./" in path or path.startswith("./") or path.endswith(("/", "/."))
        p = source_path(path) if weird else path
        directory = "" if (s := p.rfind("/")) < 0 else ("/" if s == 0 else p[:s])
        if not directory_status(directory)[1]:
            continue
        name = p[s + 1 :]
        if name.endswith(".d.ts") or ".stories." in name or is_fast_test_name(name):
            continue
        by_dir[parent := directory or "."].append(path)
        if path in checked:
            checked_dirs.add(parent)
    return {d: files for d in checked_dirs if len(files := by_dir[d]) >= MIN_CLUSTER_SIZE * MIN_CLUSTERS}


def check_feature_cohesion(paths: list[str]) -> list[Finding]:
    checked, (sources, edges) = set(paths), repository_import_graph(paths)
    barrels = _find_barrels(sources)
    if not (candidates := _candidate_dirs(sources, barrels, checked)):
        return []
    outgoing = _outgoing_graph(edges, barrels)
    return [
        f for d, fs in sorted(candidates.items()) if (f := _directory_finding(d, fs, outgoing, checked)) is not None
    ]


CHECK = PathCheck(check_id=CHECK_ID, title="Mixed Features in Directory", summary=SUMMARY, run=check_feature_cohesion)
