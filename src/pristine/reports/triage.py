from collections.abc import Iterator, Mapping, Sequence
from dataclasses import dataclass, field
from types import MappingProxyType
from typing import Protocol

from pristine.reports.findings import Finding, FindingKind, Severity, TriageSlice

__all__ = ["DependencyEdge", "FileTriage", "TriageSlice", "ranked_files", "ranked_files_topological", "ranked_groups"]
type Counts = Mapping[str, int]
type Edges = Sequence[DependencyEdge] | None
type GroupResult = tuple[list[Finding], list[TriageSlice], int, int, dict[str, int]]
_EMPTY: Counts = MappingProxyType(dict[str, int]())


class DependencyEdge(Protocol):
    @property
    def source(self) -> str: ...
    @property
    def target(self) -> str: ...


@dataclass(frozen=True, slots=True)
class FileTriage:
    path: str
    findings: tuple[Finding, ...]
    fix_counts: Counts = field(init=False, repr=False, compare=False)
    verify_counts: Counts = field(init=False, repr=False, compare=False)
    errors: int = field(init=False, repr=False, compare=False)

    def __post_init__(self) -> None:
        fix, ver, errs = dict[str, int](), dict[str, int](), 0
        for _, _, cid, sev, _, kind in self.findings:
            errs += sev is Severity.ERROR
            target = fix if kind is FindingKind.CODE else ver
            target[cid] = target.get(cid, 0) + 1
        _SET_FIX(self, fix)
        _SET_VERIFY(self, ver or _EMPTY)
        _SET_ERRORS(self, errs)

    def by_check(self, kind: FindingKind) -> dict[str, int]:
        return _ordered(self.fix_counts if kind is FindingKind.CODE else self.verify_counts)

    def record(self) -> dict[str, object]:
        f, v = _ordered(self.fix_counts), _ordered(self.verify_counts)
        return {"path": self.path, "distinct_checks": len(f), "findings": len(self.findings), "fix": f, "verify": v}

    @property
    def distinct_checks(self) -> int:
        return len(self.fix_counts)


_SET_PATH, _SET_FINDINGS, _SET_FIX, _SET_VERIFY, _SET_ERRORS = (
    vars(FileTriage)[n].__set__ for n in ("path", "findings", "fix_counts", "verify_counts", "errors")
)


def _ordered(counts: Counts) -> dict[str, int]:
    return dict(counts) if len(counts) <= 1 else dict(sorted(counts.items()))


def _make_entry(path: str, items: tuple[Finding, ...], fix: Counts, ver: Counts, errs: int) -> FileTriage:
    entry = object.__new__(FileTriage)
    _SET_PATH(entry, path)
    _SET_FINDINGS(entry, items)
    _SET_FIX(entry, fix)
    _SET_VERIFY(entry, ver)
    _SET_ERRORS(entry, errs)
    return entry


def _scan_contiguous(findings: list[Finding]) -> tuple[list[TriageSlice], int, int, dict[str, int]] | None:
    slices, counts = list[TriageSlice](), dict[str, int]()
    code, error = FindingKind.CODE, Severity.ERROR
    cur_path, start, prev_path = findings[0][0], 0, None
    cur_fix, cur_ver, cur_errors, total_errors, total_ver = dict[str, int](), None, 0, 0, 0
    cur_fix_get = cur_fix.get
    for i, finding in enumerate(findings):
        path = finding[0]
        changed = path != cur_path
        if changed and prev_path is not None and cur_path <= prev_path:
            return None
        if changed:
            prev_path, total_errors = cur_path, total_errors + cur_errors
            slices.append((cur_path, start, i, cur_fix, _EMPTY if cur_ver is None else cur_ver, cur_errors))
            cur_path, start, cur_fix, cur_ver, cur_errors = path, i, {}, None, 0
            cur_fix_get = cur_fix.get
        cur_errors += finding[3] is error
        cid = finding[2]
        counts[cid] = counts[cid] + 1 if cid in counts else 1
        if finding[5] is code:
            cur_fix[cid] = cur_fix_get(cid, 0) + 1
        else:
            total_ver, cur_ver = total_ver + 1, cur_ver or {}
            cur_ver[cid] = cur_ver.get(cid, 0) + 1
    if prev_path is not None and cur_path <= prev_path:
        return None
    slices.append((cur_path, start, len(findings), cur_fix, _EMPTY if cur_ver is None else cur_ver, cur_errors))
    return slices, total_errors + cur_errors, total_ver, counts


def _build_graph(paths: Sequence[str], edges: Sequence[DependencyEdge]) -> tuple[list[set[int]], list[int]]:
    node_id = {path: idx for idx, path in enumerate(paths)}
    adj, in_degree, get_id = [set[int]() for _ in paths], [0] * len(paths), node_id.get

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
        index[node], lowlink[node], on_stack[node] = next_idx[0], next_idx[0], True
        next_idx[0] += 1
        scc_stack.append(node)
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


def _order_slices(slices: list[TriageSlice], edges: Edges, order: str) -> list[TriageSlice]:
    if order == "topo" and edges is not None:
        adj, in_deg = _build_graph([s[0] for s in slices], edges)
        ranks = _tarjan_ranks(adj)
        idx = sorted(range(len(slices)), key=lambda i: (ranks[i], -in_deg[i], -len(slices[i][3]), slices[i][0]))
        return [slices[i] for i in idx]
    buckets: dict[int, list[TriageSlice]] = {}
    for item in slices:
        buckets.setdefault(len(item[3]), []).append(item)
    return [item for key in sorted(buckets, reverse=True) for item in buckets[key]]


def ranked_files_topological(findings: list[Finding], edges: Sequence[DependencyEdge]) -> list[FileTriage]:
    return ranked_files(findings, edges=edges, order="topo")


def ranked_files(findings: list[Finding], edges: Edges = None, order: str = "density") -> list[FileTriage]:
    backing, slices, _, _, _ = ranked_groups(findings, edges=edges, order=order)
    return [_make_entry(p, tuple(backing[s:e]), fix, ver, err) for p, s, e, fix, ver, err in slices]


def ranked_groups(findings: list[Finding], edges: Edges = None, order: str = "density") -> GroupResult:
    if not findings:
        return findings, [], 0, 0, {}
    backing = findings
    if (scanned := _scan_contiguous(backing)) is None:
        by_path: dict[str, list[Finding]] = {}
        for finding in findings:
            by_path.setdefault(finding[0], []).append(finding)
        backing = [f for path in sorted(by_path) for f in by_path[path]]
        scanned = _scan_contiguous(backing)
    slices, errors, ver, counts = scanned or ([], 0, 0, dict[str, int]())
    return backing, _order_slices(slices, edges, order), errors, ver, counts
