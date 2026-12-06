from collections.abc import Iterator, Mapping, Sequence
from dataclasses import dataclass, field
from itertools import groupby
from operator import itemgetter
from types import MappingProxyType
from typing import Protocol

from pristine.reports.findings import Finding, FindingKind, Severity

__all__ = ["DependencyEdge", "FileTriage", "ranked_files", "ranked_files_topological"]
_EMPTY: Mapping[str, int] = MappingProxyType(dict[str, int]())
_PATH_OF = itemgetter(0)


class DependencyEdge(Protocol):
    @property
    def source(self) -> str: ...

    @property
    def target(self) -> str: ...


@dataclass(frozen=True, slots=True)
class FileTriage:
    path: str
    findings: tuple[Finding, ...]
    fix_counts: Mapping[str, int] = field(init=False, repr=False, compare=False)
    verify_counts: Mapping[str, int] = field(init=False, repr=False, compare=False)
    errors: int = field(init=False, repr=False, compare=False)

    def __post_init__(self) -> None:
        built = _build_entry(self.path, self.findings)
        _SET_FIX(self, built.fix_counts)
        _SET_VERIFY(self, built.verify_counts)
        _SET_ERRORS(self, built.errors)

    def by_check(self, kind: FindingKind) -> dict[str, int]:
        return _ordered(self.fix_counts if kind is FindingKind.CODE else self.verify_counts)

    def record(self) -> dict[str, object]:
        fix, ver = _ordered(self.fix_counts), _ordered(self.verify_counts)
        return {
            "path": self.path,
            "distinct_checks": len(self.fix_counts),
            "findings": len(self.findings),
            "fix": fix,
            "verify": ver,
        }

    @property
    def distinct_checks(self) -> int:
        return len(self.fix_counts)


_SET_PATH, _SET_FINDINGS, _SET_FIX, _SET_VERIFY, _SET_ERRORS = (
    vars(FileTriage)[n].__set__ for n in ("path", "findings", "fix_counts", "verify_counts", "errors")
)


def _ordered(counts: Mapping[str, int]) -> dict[str, int]:
    return dict(counts) if len(counts) <= 1 else dict(sorted(counts.items()))


def _build_entry(path: str, items: tuple[Finding, ...]) -> FileTriage:
    fix, errors, code, error = dict[str, int](), 0, FindingKind.CODE, Severity.ERROR
    verify: dict[str, int] | None = None
    for _, _, cid, severity, _, kind in items:
        if severity is error:
            errors += 1
        if kind is code:
            fix[cid] = fix.get(cid, 0) + 1
        else:
            verify = {} if verify is None else verify
            verify[cid] = verify.get(cid, 0) + 1
    entry = object.__new__(FileTriage)
    _SET_PATH(entry, path)
    _SET_FINDINGS(entry, items)
    _SET_FIX(entry, fix)
    _SET_VERIFY(entry, _EMPTY if verify is None else verify)
    _SET_ERRORS(entry, errors)
    return entry


def _group_findings(findings: list[Finding]) -> list[FileTriage]:
    if not findings:
        return []
    result, seen = list[FileTriage](), dict[str, int]()
    append = result.append
    for path, entries in groupby(findings, key=_PATH_OF):
        items = tuple(entries)
        if (index := seen.get(path)) is None:
            seen[path] = len(result)
            append(_build_entry(path, items))
        else:
            result[index] = _build_entry(path, result[index].findings + items)
    return result


def _build_graph(files: list[FileTriage], edges: Sequence[DependencyEdge]) -> tuple[list[set[int]], list[int]]:
    node_id = {file.path: idx for idx, file in enumerate(files)}
    adj, in_degree, get_id = [set[int]() for _ in files], [0] * len(files), node_id.get

    def intern(name: str) -> int:
        node_id[name] = nid = len(adj)
        adj.append(set())
        in_degree.append(0)
        return nid

    for edge in edges:
        sid = intern(edge.source) if (sid := get_id(edge.source)) is None else sid
        did = intern(edge.target) if (did := get_id(edge.target)) is None else did
        if sid != did and did not in adj[sid]:
            adj[sid].add(did)
            in_degree[did] += 1
    return adj, in_degree


def _pop_scc(root: int, adj: list[set[int]], stack: list[int], on_stack: list[bool], ranks: list[int]) -> None:
    if stack[-1] == root:
        on_stack[stack.pop()] = False
        ranks[root] = max((ranks[t] + 1 for t in adj[root] if ranks[t] >= 0), default=0)
        return
    members, on_stack[root] = [root], False
    while (node := stack.pop()) != root:
        on_stack[node] = False
        members.append(node)
    rank = max((ranks[t] + 1 for u in members for t in adj[u] if ranks[t] >= 0), default=0)
    for u in members:
        ranks[u] = rank


def _tarjan_ranks(adj: list[set[int]]) -> list[int]:
    n = len(adj)
    index, lowlink, on_stack, ranks = [-1] * n, [0] * n, [False] * n, [-1] * n
    scc_stack, next_idx, call_stack = list[int](), [0], list[tuple[int, Iterator[int]]]()

    def push(node: int) -> None:
        index[node] = lowlink[node] = next_idx[0]
        next_idx[0] += 1
        scc_stack.append(node)
        on_stack[node] = True
        call_stack.append((node, iter(adj[node])))

    def step() -> None:
        node, neighbors = call_stack[-1]
        for target in neighbors:
            if index[target] == -1:
                push(target)
                return
            if on_stack[target] and index[target] < lowlink[node]:
                lowlink[node] = index[target]
        call_stack.pop()
        if call_stack:
            lowlink[call_stack[-1][0]] = min(lowlink[call_stack[-1][0]], lowlink[node])
        if lowlink[node] == index[node]:
            _pop_scc(node, adj, scc_stack, on_stack, ranks)

    for start in range(n):
        if index[start] != -1:
            continue
        push(start)
        while call_stack:
            step()
    return ranks


def ranked_files_topological(findings: list[Finding], edges: Sequence[DependencyEdge]) -> list[FileTriage]:
    if not (files := _group_findings(findings)):
        return []
    adj, in_degree = _build_graph(files, edges)
    ranks = _tarjan_ranks(adj)
    order = sorted(range(len(files)), key=lambda i: (ranks[i], -in_degree[i], -files[i].distinct_checks, files[i].path))
    return [files[i] for i in order]


def ranked_files(
    findings: list[Finding], edges: Sequence[DependencyEdge] | None = None, order: str = "density"
) -> list[FileTriage]:
    if order == "topo" and edges is not None:
        return ranked_files_topological(findings, edges)
    return sorted(_group_findings(findings), key=lambda file: (-file.distinct_checks, file.path))
