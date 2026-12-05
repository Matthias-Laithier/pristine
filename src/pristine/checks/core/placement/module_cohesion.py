import ast
import os
import re
from collections import defaultdict

from pristine.checks.core.placement.feature_cohesion import connected_clusters, disjoint_group_count
from pristine.checks.core.readability.function_clones import is_test_directory, is_test_name
from pristine.checks.definitions import PathCheck
from pristine.imports.barrels import SCRIPT_INDEX_NAMES, is_pure_barrel_source
from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.import_cache import ImportCache
from pristine.imports.repository import ImportedSymbolReader, parsed_ast, repository_import_graph
from pristine.reports.findings import Finding, Severity
from pristine.syntax.match_groups import group_text

CHECK_ID, CACHE_NAME, MIN_PUBLIC, MIN_CLUSTER_SIZE, ERROR_CLUSTERS = "STR-19", "cohesion-v2", 4, 2, 3
DEF_NODES = (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)
SCRIPT_NOISE = re.compile(r"//[^\n]*|/\*.*?\*/|'(?:\\.|[^'\\\n])*'|\"(?:\\.|[^\"\\\n])*\"|`(?:\\.|[^`\\])*`", re.DOTALL)
SCRIPT_DECL = re.compile(
    r"^(?P<export>export\s+(?:default\s+)?)?(?:declare\s+)?(?:async\s+)?"
    r"(?:function\*?|const|let|var|class|interface|type|enum)\s+(?P<name>[A-Za-z_$][\w$]*)",
    re.MULTILINE,
)
IDENTIFIERS = re.compile(r"\b[A-Za-z_$][\w$]*\b")
type Graph = dict[str, set[str]]
type Symbols = tuple[set[str], Graph]


def _assigned_names(stmt: ast.stmt) -> list[str]:
    if isinstance(stmt, DEF_NODES):
        return [stmt.name]
    if isinstance(stmt, ast.Assign):
        return [t.id for t in stmt.targets if isinstance(t, ast.Name)]
    target = stmt.target if isinstance(stmt, ast.AnnAssign) else stmt.name if isinstance(stmt, ast.TypeAlias) else None
    return [target.id] if isinstance(target, ast.Name) else []


def _link_all(neighbors: Graph, node: str, targets: set[str]) -> None:
    neighbors.setdefault(node, set()).update(targets)
    for target in targets:
        neighbors.setdefault(target, set()).add(node)


def _python_symbols(path: str, text: str) -> Symbols:
    if text.count("def ") + text.count("class ") < MIN_PUBLIC or (module := parsed_ast(path, text)) is None:
        return set(), {}
    public = {s.name for s in module.body if isinstance(s, DEF_NODES) and not s.name.startswith("_")}
    if len(public) < MIN_PUBLIC:
        return set(), {}
    decls = [(stmt, names) for stmt in module.body if (names := _assigned_names(stmt))]
    declared, neighbors = {n for _, ns in decls for n in ns}, defaultdict[str, set[str]](set)
    for stmt, names in decls:
        refs = {node.id for node in ast.walk(stmt) if isinstance(node, ast.Name) and node.id in declared}
        for name in names:
            _link_all(neighbors, name, refs - {name})
    return public, neighbors


def _strip_noise(match: re.Match[str]) -> str:
    raw = match.group()
    if not raw.startswith("`"):
        return "\n" * raw.count("\n")
    out, i, depth = list[str](), 1, 0
    while i < len(raw) - 1:
        ch = raw[i]
        if depth == 0 and raw[i : i + 2] == "${":
            depth, i = 1, i + 2
            out.append(" ")
        elif depth == 0 and ch == "\\":
            i += 2
        else:
            depth += ((ch == "{") - (ch == "}")) if depth else 0
            out.append(ch if depth or ch == "\n" else " ")
            i += 1
    return "".join(out)


def _script_symbols(text: str) -> Symbols:
    if text.count("export") < MIN_PUBLIC:
        return set(), {}
    cleaned = SCRIPT_NOISE.sub(_strip_noise, text)
    names = [(m, name) for m in SCRIPT_DECL.finditer(cleaned) if (name := group_text(m, "name")) is not None]
    public = {name for m, name in names if m["export"] is not None}
    if len(public) < MIN_PUBLIC:
        return set(), {}
    declared, neighbors = {name for _, name in names}, defaultdict[str, set[str]](set)
    for (match, name), end in zip(names, [*(m.start() for m, _ in names[1:]), len(cleaned)], strict=True):
        _link_all(neighbors, name, set(IDENTIFIERS.findall(cleaned, match.start(), end)) & declared - {name})
    return public, neighbors


def _compact_clusters(path: str, text: str) -> str:
    public, neighbors = _python_symbols(path, text) if path.endswith(".py") else _script_symbols(text)
    clusters = list(connected_clusters(public, neighbors)) if public else []
    if not clusters or any(len(c) > len(public) - MIN_CLUSTER_SIZE for c in clusters):
        return ""
    return "|".join(",".join(sorted(c)) for c in clusters)


class _ClusterMerge:
    def __init__(self, clusters: list[list[str]]) -> None:
        self.cid, self.importer_root = {n: i for i, cl in enumerate(clusters) for n in cl}, dict[str, int]()
        self.max_single, self.parents = len(self.cid) - MIN_CLUSTER_SIZE, {i: i for i in range(len(clusters))}
        self.sizes, self.dirs = [len(c) for c in clusters], [set[str]() for _ in clusters]

    def find(self, idx: int) -> int:
        while (parent := self.parents[idx]) != idx:
            idx = parent
        return idx

    def merge(self, importer: str, directory: str, names: list[str]) -> bool:
        prev = self.importer_root.get(importer)
        root = self.importer_root[importer] = self.find(self.cid[names[0]] if prev is None else prev)
        self.dirs[root].add(directory)
        for name in names:
            if (other := self.find(self.cid[name])) == root:
                continue
            self.parents[other], self.sizes[root], self.sizes[other] = root, self.sizes[root] + self.sizes[other], 0
            self.dirs[root].update(self.dirs[other])
            self.dirs[other].clear()
            if self.sizes[root] > self.max_single:
                return False
        return True


def _module_finding(
    path: str, encoded: str, incoming: list[ImportEdge], reader: ImportedSymbolReader, dir_of: dict[str, str]
) -> Finding | None:
    merger, is_py = _ClusterMerge([part.split(",") for part in encoded.split("|")]), path.endswith(".py")
    stem = os.path.splitext(path[path.rfind("/") + 1 :])[0] if is_py else ""
    for edge in incoming:
        names = reader.names_at(edge.source, edge.line, merger.cid, is_py=is_py, stem=stem)
        if names is None or (names and not merger.merge(edge.source, dir_of[edge.source], names)):
            return None
    ps, sz = merger.parents, merger.sizes
    active = [d for i, d in enumerate(merger.dirs) if d and ps[i] == i and sz[i] >= MIN_CLUSTER_SIZE]
    if len(active) < MIN_CLUSTER_SIZE:
        return None
    two = len(active) == MIN_CLUSTER_SIZE
    groups = (MIN_CLUSTER_SIZE if active[0].isdisjoint(active[1]) else 1) if two else disjoint_group_count(iter(active))
    msg = f"module '{path}' holds {groups} unrelated symbol groups used by disjoint directories; split into focused modules"
    severity = Severity.ERROR if groups >= ERROR_CLUSTERS else Severity.WARNING
    return Finding(path, 1, CHECK_ID, severity, msg) if groups >= MIN_CLUSTER_SIZE else None


def _incoming_edges(
    sources: dict[str, SourceFile], edges: list[ImportEdge]
) -> tuple[dict[str, str], set[str], dict[str, list[ImportEdge]]]:
    dir_of, excluded, py_inits, test_names = dict[str, str](), set[str](), set[str](), dict[str, bool]()
    for p in sources:
        slash = p.rfind("/")
        d, name = (p[:slash] or "/", p[slash + 1 :]) if slash >= 0 else (".", p)
        dir_of[p] = d
        if name == "__init__.py":
            py_inits.add(p)
        if name in SCRIPT_INDEX_NAMES or is_test_directory("" if d == "." else d):
            excluded.add(p)
            continue
        if test_names[name] if name in test_names else test_names.setdefault(name, is_test_name(name)):
            excluded.add(p)
    incoming, checked = defaultdict[str, list[ImportEdge]](list), dict[str, bool]()
    for edge in edges:
        if (src := edge.source) == edge.target or src in excluded:
            continue
        if py_inits and src in py_inits and checked.setdefault(src, is_pure_barrel_source(sources[src])):
            excluded.add(src)
            continue
        incoming[edge.target].append(edge)
    return dir_of, excluded, incoming


def _has_multiple_dirs(edges: list[ImportEdge], dir_of: dict[str, str]) -> bool:
    return any(dir_of[edge.source] != dir_of[edges[0].source] for edge in edges)


def check_module_cohesion(paths: list[str]) -> list[Finding]:
    sources, edges = repository_import_graph(paths)
    dir_of, excluded, incoming = _incoming_edges(sources, edges)
    cache, path_set, findings = ImportCache.open(CACHE_NAME), set(paths), list[Finding]()
    reader = ImportedSymbolReader(sources, cache)
    for p, inc in incoming.items():
        if len(inc) < MIN_CLUSTER_SIZE or p in excluded or p not in path_set or p.endswith(("__init__.py", ".d.ts")):
            continue
        if not _has_multiple_dirs(inc, dir_of):
            continue
        enc = reader.slot_value(p, 0, lambda text, path=p: _compact_clusters(path, text))
        if enc and (finding := _module_finding(p, enc, inc, reader, dir_of)) is not None:
            findings.append(finding)
    if cache is not None:
        cache.save()
    return sorted(findings, key=lambda f: f.path)


CHECK = PathCheck(
    CHECK_ID,
    "Mixed-Concern Modules",
    "Production modules with 4+ public top-level symbols whose intra-file and co-import graph splits into "
    "2+ multi-symbol clusters consumed by disjoint directories (warning for 2 groups, error for 3+).",
    check_module_cohesion,
)
