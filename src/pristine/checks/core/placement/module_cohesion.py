import ast
import os
import re
from collections import defaultdict

from pristine.checks.core.placement.feature_cohesion import connected_clusters, disjoint_group_count
from pristine.checks.core.readability.function_clones import ExtractionCache, is_test_directory, is_test_name
from pristine.checks.definitions import PathCheck
from pristine.imports.barrels import pure_barrels
from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.python_statements import PythonImport, python_imports
from pristine.imports.repository import parsed_ast, repository_import_graph, session_python_imports
from pristine.reports.findings import Finding, Severity
from pristine.syntax.match_groups import group_text

CHECK_ID = "STR-19"
MIN_PUBLIC, MIN_CLUSTER_SIZE, ERROR_CLUSTERS, MAX_IMPORT_LINES = 4, 2, 3, 20
DEF_NODES = (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)
SCRIPT_NOISE = re.compile(r"//[^\n]*|/\*.*?\*/|'(?:\\.|[^'\\\n])*'|\"(?:\\.|[^\"\\\n])*\"|`(?:\\.|[^`\\])*`", re.DOTALL)
SCRIPT_DECL = re.compile(
    r"^(?P<export>export\s+(?:default\s+)?)?(?:declare\s+)?(?:async\s+)?"
    r"(?:function\*?|const|let|var|class|interface|type|enum)\s+(?P<name>[A-Za-z_$][\w$]*)",
    re.MULTILINE,
)
IDENTIFIERS = re.compile(r"\b[A-Za-z_$][\w$]*\b")
SCRIPT_NAMED = re.compile(r"^\s*(?:import|export)\s+(?:type\s+)?\{([^}]+)\}\s+from\s+['\"`]", re.DOTALL)
SCRIPT_SPEC = re.compile(r"^(?:type\s+)?([A-Za-z_$][\w$]*)")

type Graph = dict[str, set[str]]
type Symbols = tuple[set[str], Graph]


def _assigned_names(stmt: ast.stmt) -> list[str]:
    if isinstance(stmt, DEF_NODES):
        return [stmt.name]
    if isinstance(stmt, ast.Assign):
        return [target.id for target in stmt.targets if isinstance(target, ast.Name)]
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
    declarations = [(stmt, names) for stmt in module.body if (names := _assigned_names(stmt))]
    declared = {name for _, names in declarations for name in names}
    neighbors: Graph = defaultdict(set)
    for stmt, names in declarations:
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


def _symbol_graph(source: SourceFile, cache: ExtractionCache | None) -> Symbols:
    path = source.path
    compute = (lambda text: _python_symbols(path, text)) if path.endswith(".py") else _script_symbols
    return compute(source.text) if cache is None else cache.symbol_graph(source, compute)


def _script_import(lines: list[str], line: int, public: set[str]) -> set[str] | None:
    match = SCRIPT_NAMED.match("\n".join(lines[max(line - 1, 0) : line - 1 + MAX_IMPORT_LINES]))
    if match is None:
        return None
    return public.intersection(m[1] for spec in match[1].split(",") if (m := SCRIPT_SPEC.match(spec.strip())))


def _python_import(stmts: list[PythonImport], public: set[str], stem: str) -> set[str] | None:
    imported: set[str] = set()
    for stmt in stmts:
        if matched := public.intersection(stmt.names):
            imported.update(matched)
        elif not stmt.names or stem in stmt.names:
            return None
    return imported


class ImportNames:
    def __init__(self, sources: dict[str, SourceFile]) -> None:
        self.sources = sources
        self.lines: dict[str, list[str]] = {}
        self.python: dict[str, dict[int, list[PythonImport]]] = {}

    def names_at(self, edge: ImportEdge, public: set[str], stem: str) -> set[str] | None:
        path = edge.source
        if not edge.target.endswith(".py"):
            if (lines := self.lines.get(path)) is None:
                lines = self.lines[path] = self.sources[path].text.splitlines()
            return _script_import(lines, edge.line, public)
        if (grouped := self.python.get(path)) is None:
            grouped = self.python[path] = defaultdict(list)
            for stmt in session_python_imports(path) or python_imports(self.sources[path].text):
                grouped[stmt.line].append(stmt)
        return _python_import(grouped.get(edge.line, []), public, stem)


def _consumers(path: str, graph: Symbols, incoming: list[ImportEdge], imports: ImportNames) -> Graph | None:
    public, neighbors = graph
    stem, by_importer = os.path.splitext(os.path.basename(path))[0], defaultdict[str, set[str]](set)
    for edge in incoming:
        if (names := imports.names_at(edge, public, stem)) is None:
            return None
        by_importer[edge.source].update(names)
    consumers: Graph = defaultdict(set)
    for importer, names in by_importer.items():
        if names:
            _link_all(neighbors, first := min(names), names - {first})
        parent = os.path.dirname(importer) or "."
        for name in names:
            consumers[name].add(parent)
    return consumers


def _module_finding(path: str, graph: Symbols, incoming: list[ImportEdge], imports: ImportNames) -> Finding | None:
    public, neighbors = graph
    if not public or any(len(c) > len(public) - MIN_CLUSTER_SIZE for c in connected_clusters(public, neighbors)):
        return None
    if (consumers := _consumers(path, graph, incoming, imports)) is None:
        return None
    groups = disjoint_group_count(
        d
        for c in connected_clusters(public, neighbors)
        if len(c) >= MIN_CLUSTER_SIZE
        if (d := set().union(*(consumers[s] for s in c)))
    )
    msg = f"module '{path}' holds {groups} unrelated symbol groups used by disjoint directories; split into focused modules"
    severity = Severity.ERROR if groups >= ERROR_CLUSTERS else Severity.WARNING
    return Finding(path, 1, CHECK_ID, severity, msg) if groups >= MIN_CLUSTER_SIZE else None


def check_module_cohesion(paths: list[str]) -> list[Finding]:
    sources, edges = repository_import_graph(paths)
    excluded = pure_barrels(sources) | {
        p for p in sources if is_test_name(os.path.basename(p)) or is_test_directory(os.path.dirname(p))
    }
    incoming: dict[str, list[ImportEdge]] = defaultdict(list)
    for edge in (e for e in edges if e.source != e.target and e.source not in excluded):
        incoming[edge.target].append(edge)
    cache, imports = ExtractionCache.open("cohesion-v1"), ImportNames(sources)
    findings = [
        f
        for p in sorted(set(paths))
        if p in sources and p not in excluded and not p.endswith(("__init__.py", ".d.ts"))
        if len({os.path.dirname(e.source) or "." for e in incoming[p]}) >= MIN_CLUSTER_SIZE
        if (f := _module_finding(p, _symbol_graph(sources[p], cache), incoming[p], imports)) is not None
    ]
    if cache is not None:
        cache.save()
    return findings


CHECK = PathCheck(
    CHECK_ID,
    "Mixed-Concern Modules",
    "Production modules with 4+ public top-level symbols whose intra-file and co-import graph splits into "
    "2+ multi-symbol clusters consumed by disjoint directories (warning for 2 groups, error for 3+).",
    check_module_cohesion,
)
