from collections import defaultdict, deque
from collections.abc import Iterable, Sequence
from dataclasses import dataclass, field
from itertools import groupby
from operator import attrgetter
from typing import Protocol

from pristine.reports.findings import Finding, FindingKind

__all__ = ["DependencyEdge", "FileTriage", "ranked_files", "ranked_files_topological"]
_FINDING_PATH = attrgetter("path")


class DependencyEdge(Protocol):
    @property
    def source(self) -> str: ...

    @property
    def target(self) -> str: ...


@dataclass(frozen=True, slots=True)
class FileTriage:
    path: str
    findings: tuple[Finding, ...]
    _fix: dict[str, int] = field(init=False, repr=False, compare=False)
    _verify: dict[str, int] = field(init=False, repr=False, compare=False)

    def __post_init__(self) -> None:
        fix: dict[str, int] = {}
        verify: dict[str, int] = {}
        code = FindingKind.CODE
        for finding in self.findings:
            counts = fix if finding.kind is code else verify
            check = finding.check_id
            counts[check] = counts.get(check, 0) + 1
        object.__setattr__(self, "_fix", fix)
        object.__setattr__(self, "_verify", verify)

    def by_check(self, kind: FindingKind) -> dict[str, int]:
        counts = self._fix if kind is FindingKind.CODE else self._verify
        return _ordered(counts)

    def record(self) -> dict[str, object]:
        return {
            "path": self.path,
            "distinct_checks": len(self._fix),
            "findings": len(self.findings),
            "fix": _ordered(self._fix),
            "verify": _ordered(self._verify),
        }

    @property
    def distinct_checks(self) -> int:
        return len(self._fix)


def _ordered(counts: dict[str, int]) -> dict[str, int]:
    return counts.copy() if len(counts) <= 1 else dict(sorted(counts.items()))


def _group_findings(findings: list[Finding]) -> list[FileTriage]:
    grouped: defaultdict[str, list[Finding]] = defaultdict(list)
    for path, entries in groupby(findings, key=_FINDING_PATH):
        grouped[path].extend(entries)
    return [FileTriage(path, tuple(entries)) for path, entries in grouped.items()]


def _build_graphs(
    files: list[FileTriage], edges: Sequence[DependencyEdge]
) -> tuple[dict[str, set[str]], dict[str, set[str]]]:
    graph: dict[str, set[str]] = {file.path: set() for file in files}
    reverse: dict[str, set[str]] = {file.path: set() for file in files}
    for edge in edges:
        source, target = edge.source, edge.target
        source_targets = graph.setdefault(source, set())
        graph.setdefault(target, set())
        reverse.setdefault(source, set())
        target_sources = reverse.setdefault(target, set())
        if source != target:
            source_targets.add(target)
            target_sources.add(source)
    return graph, reverse


def _push_unvisited(stack: list[tuple[str, bool]], neighbors: Iterable[str], visited: set[str]) -> None:
    for neighbor in neighbors:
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
            _push_unvisited(stack, graph[node], visited)


def _enqueue_component(
    neighbors: Iterable[str], representative: str, scc_of: dict[str, str], queue: deque[str]
) -> None:
    for neighbor in neighbors:
        if neighbor not in scc_of:
            scc_of[neighbor] = representative
            queue.append(neighbor)


def _collect_component(start: str, reverse: dict[str, set[str]], scc_of: dict[str, str]) -> None:
    queue = deque([start])
    scc_of[start] = start
    while queue:
        node = queue.popleft()
        _enqueue_component(reverse[node], start, scc_of, queue)


def _strongly_connected_components(graph: dict[str, set[str]], reverse: dict[str, set[str]]) -> dict[str, str]:
    visited: set[str] = set()
    order: list[str] = []
    for node in graph:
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
    for consumer in consumers:
        ranks[consumer] = max(ranks[consumer], next_rank)
        remaining[consumer] -= 1
        if remaining[consumer] == 0:
            queue.append(consumer)


def _component_ranks(graph: dict[str, set[str]], scc_of: dict[str, str]) -> dict[str, int]:
    all_sccs = set(scc_of.values())
    deps: dict[str, set[str]] = {scc: set() for scc in all_sccs}
    dependents: dict[str, set[str]] = {scc: set() for scc in all_sccs}
    for source, targets in graph.items():
        _add_condensed_edges(scc_of[source], targets, scc_of, deps, dependents)
    remaining = {scc: len(deps[scc]) for scc in all_sccs}
    ranks = dict.fromkeys(all_sccs, 0)
    queue = deque(scc for scc in all_sccs if remaining[scc] == 0)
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
        key=lambda file: (ranks[scc_of[file.path]], -len(reverse[file.path]), -file.distinct_checks, file.path),
    )


def ranked_files(
    findings: list[Finding],
    edges: Sequence[DependencyEdge] | None = None,
    order: str = "density",
) -> list[FileTriage]:
    if order == "topo" and edges is not None:
        return ranked_files_topological(findings, edges)
    return sorted(_group_findings(findings), key=lambda file: (-file.distinct_checks, file.path))
