import os
from collections import defaultdict, deque
from pathlib import Path, PurePosixPath

from pristine.contract import ContractError, RepoContract, load_contract
from pristine.files.discovery import discover_files, relative_to
from pristine.files.path_roles import is_test_path
from pristine.imports.cycles import cyclic_components
from pristine.imports.edges import ImportEdge
from pristine.imports.repository import repository_import_graph

EXIT_CLEAN = 0
EXIT_THRESHOLD_EXCEEDED = 1
EXIT_USAGE = 2
EXIT_UNRESOLVED = 3


def load_safe_contract(anchor: Path) -> tuple[RepoContract | None, ContractError | None]:
    try:
        return load_contract(anchor), None
    except ContractError as error:
        return None, error


def contract_exclude_patterns(contract: RepoContract | None) -> list[str]:
    if contract is None or not contract.exclude:
        return []
    if contract.root_dir is None:
        return list(contract.exclude)
    cwd = Path.cwd().resolve().as_posix()
    in_root = cwd != contract.root_dir and cwd.startswith(f"{contract.root_dir}/")
    prefix = f"{cwd.removeprefix(f'{contract.root_dir}/')}/" if in_root else ""
    if not prefix:
        return list(contract.exclude)
    adjusted = [pattern.removeprefix(prefix) for pattern in contract.exclude if pattern.startswith(prefix)]
    return [*contract.exclude, *adjusted]


def scope_relative(path: str, root: str) -> str:
    return relative_to(os.path.realpath(path), root)


def is_ancestor_dir(first: str, second: str) -> bool:
    first_parts = PurePosixPath(first).parts
    second_parts = PurePosixPath(second).parts
    if first_parts == (".",):
        return second_parts != (".",)
    return len(first_parts) < len(second_parts) and second_parts[: len(first_parts)] == first_parts


def directory_graph(prod_files: list[str], prod_edges: list[ImportEdge]) -> dict[str, list[str]]:
    targets: dict[str, set[str]] = {str(PurePosixPath(path).parent): set() for path in prod_files}
    for edge in prod_edges:
        source_dir = str(PurePosixPath(edge.source).parent)
        target_dir = str(PurePosixPath(edge.target).parent)
        if (
            source_dir == target_dir
            or is_ancestor_dir(source_dir, target_dir)
            or is_ancestor_dir(target_dir, source_dir)
        ):
            continue
        targets.setdefault(source_dir, set()).add(target_dir)
        targets.setdefault(target_dir, set())
    return {directory: sorted(children) for directory, children in sorted(targets.items())}


def _scc_mapping(graph: dict[str, list[str]]) -> tuple[dict[str, str], list[list[str]]]:
    cycles = [sorted(component) for component in sorted(cyclic_components(graph), key=min)]
    scc_of = {node: node for node in graph}
    for cycle in cycles:
        representative = cycle[0]
        for node in cycle:
            scc_of[node] = representative
    return scc_of, cycles


def _condensed_dag(graph: dict[str, list[str]], scc_of: dict[str, str]) -> tuple[dict[str, list[str]], dict[str, int]]:
    edges_by_scc: dict[str, set[str]] = {scc: set() for scc in scc_of.values()}
    for source, targets in graph.items():
        source_scc = scc_of[source]
        edges_by_scc[source_scc].update(scc_of[target] for target in targets if scc_of[target] != source_scc)
    dag = {scc: sorted(children) for scc, children in sorted(edges_by_scc.items())}
    in_degree = dict.fromkeys(dag, 0)
    for children in dag.values():
        for child in children:
            in_degree[child] += 1
    return dag, in_degree


def _relax_children(
    node: str,
    dag: dict[str, list[str]],
    depths: dict[str, int],
    remaining: dict[str, int],
    queue: deque[str],
) -> None:
    next_depth = depths[node] + 1
    for child in dag[node]:
        depths[child] = max(depths[child], next_depth)
        remaining[child] -= 1
        if remaining[child] == 0:
            queue.append(child)


def _topological_depths(dag: dict[str, list[str]], in_degree: dict[str, int]) -> dict[str, int]:
    remaining = dict(in_degree)
    depths = dict.fromkeys(dag, 0)
    queue = deque(node for node in sorted(dag) if remaining[node] == 0)
    while queue:
        _relax_children(queue.popleft(), dag, depths, remaining, queue)
    return depths


def condensed_layers(graph: dict[str, list[str]]) -> tuple[list[list[str]], list[list[str]]]:
    if not graph:
        return [], []
    scc_of, cycles = _scc_mapping(graph)
    dag, in_degree = _condensed_dag(graph, scc_of)
    depths = _topological_depths(dag, in_degree)
    by_depth: dict[int, list[str]] = defaultdict(list)
    for directory in sorted(graph):
        by_depth[depths[scc_of[directory]]].append(directory)
    layers = [by_depth[depth] for depth in sorted(by_depth)]
    return layers, cycles


def reverse_adjacency(edges: list[ImportEdge]) -> dict[str, set[str]]:
    reverse: dict[str, set[str]] = defaultdict(set)
    for edge in edges:
        if edge.source != edge.target:
            reverse[edge.target].add(edge.source)
    return reverse


def reverse_closure(touched: tuple[str, ...], reverse: dict[str, set[str]]) -> set[str]:
    visited = set(touched)
    queue = deque(touched)
    while queue:
        current = queue.popleft()
        fresh = [importer for importer in reverse.get(current, ()) if importer not in visited]
        visited.update(fresh)
        queue.extend(fresh)
    return visited


def scoped_graph(target: Path, excludes: list[str]) -> tuple[list[str], list[str], list[ImportEdge]]:
    discovered = discover_files([target], excludes)
    if not discovered:
        return [], [], []
    sources, edges = repository_import_graph(discovered)
    scope = set(discovered)
    target_root = os.path.realpath(target)
    rel_map = {path: scope_relative(path, target_root) for path in sources if path in scope}
    prod_files = sorted(rel for rel in rel_map.values() if not is_test_path(PurePosixPath(rel)))
    test_files = sorted(rel for rel in rel_map.values() if is_test_path(PurePosixPath(rel)))
    prod_set = set(prod_files)
    prod_edges = [
        ImportEdge(rel_map[edge.source], rel_map[edge.target], edge.line)
        for edge in edges
        if edge.source in rel_map
        and edge.target in rel_map
        and rel_map[edge.source] in prod_set
        and rel_map[edge.target] in prod_set
        and rel_map[edge.source] != rel_map[edge.target]
    ]
    return prod_files, test_files, prod_edges
