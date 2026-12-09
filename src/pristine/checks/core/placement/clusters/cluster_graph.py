from collections.abc import Iterator

MIN_CLUSTER_SIZE = 2

type Graph = dict[str, set[str]]


def link_all(neighbors: Graph, node: str, targets: set[str]) -> None:
    neighbors.setdefault(node, set()).update(targets)
    for target in targets:
        neighbors.setdefault(target, set()).add(node)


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


def compact_clusters(public: set[str], neighbors: Graph) -> str:
    clusters = list(connected_clusters(public, neighbors))
    if any(len(c) > len(public) - MIN_CLUSTER_SIZE for c in clusters):
        return ""
    return "|".join(",".join(sorted(c)) for c in clusters)


def disjoint_group_count(groups: Iterator[set[str]]) -> int:
    merged: list[set[str]] = []
    for group in groups:
        touching = [other for other in merged if not other.isdisjoint(group)]
        merged = [other for other in merged if other.isdisjoint(group)] + [group.union(*touching)]
    return len(merged)
