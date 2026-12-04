from collections import Counter, defaultdict, deque
from collections.abc import Iterable, Sequence
from dataclasses import dataclass
from typing import Protocol

from pristine.reports.findings import Finding, FindingKind

__all__ = ["DependencyEdge", "FileTriage", "ranked_files", "ranked_files_topological"]


class DependencyEdge(Protocol):
    @property
    def source(self) -> str: ...

    @property
    def target(self) -> str: ...


@dataclass(frozen=True)
class FileTriage:
    path: str
    findings: tuple[Finding, ...]

    def by_check(self, kind: FindingKind) -> dict[str, int]:
        counts = Counter(finding.check_id for finding in self.findings if finding.kind is kind)
        return dict(sorted(counts.items()))

    @property
    def distinct_checks(self) -> int:
        return len(self.by_check(FindingKind.CODE))


def _group_findings(findings: list[Finding]) -> list[FileTriage]:
    grouped: dict[str, list[Finding]] = {}
    for finding in findings:
        grouped.setdefault(finding.path, []).append(finding)
    return [FileTriage(path, tuple(entries)) for path, entries in grouped.items()]


def _build_graphs(
    files: list[FileTriage], edges: Sequence[DependencyEdge]
) -> tuple[dict[str, set[str]], dict[str, set[str]]]:
    graph: dict[str, set[str]] = {file.path: set() for file in files}
    reverse: dict[str, set[str]] = {file.path: set() for file in files}
    for edge in edges:
        graph.setdefault(edge.source, set())
        graph.setdefault(edge.target, set())
        reverse.setdefault(edge.source, set())
        reverse.setdefault(edge.target, set())
        if edge.source != edge.target:
            graph[edge.source].add(edge.target)
            reverse[edge.target].add(edge.source)
    return graph, reverse


def _push_unvisited(stack: list[tuple[str, bool]], neighbors: Iterable[str], visited: set[str]) -> None:
    for neighbor in sorted(neighbors):
        if neighbor not in visited:
            stack.append((neighbor, False))


def _visit_finish(start: str, graph: dict[str, set[str]], visited: set[str], order: list[str]) -> None:
    stack: list[tuple[str, bool]] = [(start, False)]
    while stack:
        node, expanded = stack.pop()
        if expanded:
            order.append(node)
        elif node not in visited:
            visited.add(node)
            stack.append((node, True))
            _push_unvisited(stack, graph.get(node, ()), visited)


def _enqueue_component(
    neighbors: Iterable[str], representative: str, scc_of: dict[str, str], queue: deque[str]
) -> None:
    for neighbor in sorted(neighbors):
        if neighbor not in scc_of:
            scc_of[neighbor] = representative
            queue.append(neighbor)


def _collect_component(start: str, reverse: dict[str, set[str]], scc_of: dict[str, str]) -> None:
    queue = deque([start])
    scc_of[start] = start
    while queue:
        node = queue.popleft()
        _enqueue_component(reverse.get(node, ()), start, scc_of, queue)


def _strongly_connected_components(graph: dict[str, set[str]], reverse: dict[str, set[str]]) -> dict[str, str]:
    visited: set[str] = set()
    order: list[str] = []
    for node in sorted(graph):
        if node not in visited:
            _visit_finish(node, graph, visited, order)
    scc_of: dict[str, str] = {}
    for node in reversed(order):
        if node not in scc_of:
            _collect_component(node, reverse, scc_of)
    return scc_of


def _add_condensed_edges(
    source_scc: str,
    targets: set[str],
    scc_of: dict[str, str],
    deps: dict[str, set[str]],
    dependents: dict[str, set[str]],
) -> None:
    for target in targets:
        target_scc = scc_of[target]
        if target_scc != source_scc:
            deps[source_scc].add(target_scc)
            dependents[target_scc].add(source_scc)


def _advance_dependents(
    current: str,
    consumers: set[str],
    ranks: dict[str, int],
    remaining: dict[str, int],
    queue: deque[str],
) -> None:
    next_rank = ranks[current] + 1
    for consumer in sorted(consumers):
        ranks[consumer] = max(ranks[consumer], next_rank)
        remaining[consumer] -= 1
        if remaining[consumer] == 0:
            queue.append(consumer)


def _component_ranks(graph: dict[str, set[str]], scc_of: dict[str, str]) -> dict[str, int]:
    all_sccs = set(scc_of.values())
    deps: dict[str, set[str]] = defaultdict(set, {scc: set() for scc in all_sccs})
    dependents: dict[str, set[str]] = defaultdict(set, {scc: set() for scc in all_sccs})
    for source, targets in graph.items():
        _add_condensed_edges(scc_of[source], targets, scc_of, deps, dependents)
    remaining = {scc: len(deps[scc]) for scc in all_sccs}
    ranks = dict.fromkeys(all_sccs, 0)
    queue = deque(scc for scc in sorted(all_sccs) if remaining[scc] == 0)
    while queue:
        current = queue.popleft()
        _advance_dependents(current, dependents[current], ranks, remaining, queue)
    return ranks


def ranked_files_topological(findings: list[Finding], edges: Sequence[DependencyEdge]) -> list[FileTriage]:
    files = _group_findings(findings)
    if not files:
        return []
    graph, reverse = _build_graphs(files, edges)
    scc_of = _strongly_connected_components(graph, reverse)
    ranks = _component_ranks(graph, scc_of)
    return sorted(
        files,
        key=lambda file: (ranks[scc_of[file.path]], -len(reverse.get(file.path, ())), -file.distinct_checks, file.path),
    )


def ranked_files(
    findings: list[Finding],
    edges: Sequence[DependencyEdge] | None = None,
    order: str = "density",
) -> list[FileTriage]:
    if order == "topo" and edges is not None:
        return ranked_files_topological(findings, edges)
    return sorted(_group_findings(findings), key=lambda file: (-file.distinct_checks, file.path))
