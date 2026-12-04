import ast
import os
import re
from collections import defaultdict
from pathlib import PurePosixPath

from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import is_test_path
from pristine.imports.barrels import pure_barrels
from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.python_statements import PythonImport, python_imports
from pristine.imports.repository import parsed_ast, repository_import_graph, session_python_imports
from pristine.reports.findings import Finding, Severity
from pristine.syntax.match_groups import group_text

CHECK_ID = "STR-19"
MIN_PUBLIC_SYMBOLS, MIN_CLUSTER_SIZE, MIN_CLUSTERS, ERROR_CLUSTERS, MAX_IMPORT_LINES = 4, 2, 2, 3, 20
PYTHON_SUFFIX, PACKAGE_INIT, TYPE_DECLARATION_SUFFIX = ".py", "__init__.py", ".d.ts"
DEF_NODES = (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)
SCRIPT_NOISE = re.compile(r"//[^\n]*|/\*.*?\*/|'(?:\\.|[^'\\\n])*'|\"(?:\\.|[^\"\\\n])*\"|`(?:\\.|[^`\\])*`", re.DOTALL)
SCRIPT_DECL = re.compile(
    r"^(?P<export>export\s+(?:default\s+)?)?(?:declare\s+)?(?:async\s+)?"
    r"(?:function\*?|const|let|var|class|interface|type|enum)\s+(?P<name>[A-Za-z_$][\w$]*)",
    re.MULTILINE,
)
IDENTIFIERS = re.compile(r"\b[A-Za-z_$][\w$]*\b")
SCRIPT_NAMED_IMPORT = re.compile(r"^\s*(?:import|export)\s+(?:type\s+)?\{(?P<names>[^}]+)\}\s+from\s+['\"`]", re.DOTALL)
SCRIPT_SPEC_TRIM = re.compile(r"^(?:type\s+)?([A-Za-z_$][\w$]*)")
SUMMARY = (
    "Production modules with 4+ public top-level symbols whose intra-file and co-import graph splits into "
    "2+ multi-symbol clusters consumed by disjoint directories (warning for 2 groups, error for 3+)."
)

type Graph = dict[str, set[str]]
type Sources = dict[str, SourceFile]
type Edges = list[ImportEdge]
type EdgeCache = tuple[dict[str, dict[int, list[PythonImport]]], dict[str, list[str]]]


def _assigned_names(stmt: ast.stmt) -> list[str]:
    if isinstance(stmt, DEF_NODES):
        return [stmt.name]
    if isinstance(stmt, ast.Assign):
        return [target.id for target in stmt.targets if isinstance(target, ast.Name)]
    target = stmt.target if isinstance(stmt, ast.AnnAssign) else stmt.name if isinstance(stmt, ast.TypeAlias) else None
    return [target.id] if isinstance(target, ast.Name) else []


def _link_all(neighbors: Graph, node: str, targets: set[str]) -> None:
    neighbors[node].update(targets)
    for target in targets:
        neighbors[target].add(node)


def _python_symbol_graph(path: str, text: str) -> tuple[set[str], Graph]:
    if text.count("def ") + text.count("class ") < MIN_PUBLIC_SYMBOLS or (module := parsed_ast(path, text)) is None:
        return set(), {}
    public = {s.name for s in module.body if isinstance(s, DEF_NODES) and not s.name.startswith("_")}
    if len(public) < MIN_PUBLIC_SYMBOLS:
        return set(), {}
    nodes: dict[str, list[ast.AST]] = defaultdict(list)
    for stmt in module.body:
        for name in _assigned_names(stmt):
            nodes[name].append(stmt)
    neighbors: Graph = defaultdict(set)
    for name, defs in nodes.items():
        refs = {c.id for n in defs for c in ast.walk(n) if isinstance(c, ast.Name) and c.id in nodes and c.id != name}
        _link_all(neighbors, name, refs)
    return public, neighbors


def _strip_noise(match: re.Match[str]) -> str:
    raw = match.group(0)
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
            depth += ((ch == "{") - (ch == "}")) if depth > 0 else 0
            out.append(ch if depth > 0 else ("\n" if ch == "\n" else " "))
            i += 1
    return "".join(out)


def _script_symbol_graph(text: str) -> tuple[set[str], Graph]:
    if text.count("export") < MIN_PUBLIC_SYMBOLS:
        return set(), {}
    cleaned = SCRIPT_NOISE.sub(_strip_noise, text)
    matches = [(m, name) for m in SCRIPT_DECL.finditer(cleaned) if (name := group_text(m, "name")) is not None]
    public = {name for match, name in matches if group_text(match, "export") is not None}
    if len(public) < MIN_PUBLIC_SYMBOLS:
        return set(), {}
    all_names, neighbors = {name for _, name in matches}, defaultdict[str, set[str]](set)
    for index, (match, name) in enumerate(matches):
        end = matches[index + 1][0].start() if index + 1 < len(matches) else len(cleaned)
        _link_all(neighbors, name, set(IDENTIFIERS.findall(cleaned[match.start() : end])) & all_names - {name})
    return public, neighbors


def _edge_symbols(edge: ImportEdge, public: set[str], stem: str, sources: Sources, cache: EdgeCache) -> set[str] | None:
    imp_cache, line_cache = cache
    if not edge.target.endswith(PYTHON_SUFFIX):
        lines = line_cache.setdefault(edge.source, sources[edge.source].text.splitlines())
        match = SCRIPT_NAMED_IMPORT.match("\n".join(lines[max(edge.line - 1, 0) : edge.line - 1 + MAX_IMPORT_LINES]))
        if match is None or (raw := group_text(match, "names")) is None:
            return None
        specs = [SCRIPT_SPEC_TRIM.match(spec.strip()) for spec in raw.split(",")]
        return {name for found in specs if found is not None and (name := group_text(found, 1)) is not None} & public
    if edge.source not in imp_cache:
        grouped: dict[int, list[PythonImport]] = defaultdict(list)
        for stmt in session_python_imports(edge.source) or python_imports(sources[edge.source].text):
            grouped[stmt.line].append(stmt)
        imp_cache[edge.source] = grouped
    imported: set[str] = set()
    for stmt in imp_cache[edge.source].get(edge.line, ()):
        if matched := set(stmt.names) & public:
            imported.update(matched)
        elif not stmt.names or stem in stmt.names:
            return None
    return imported


def _walk_component(start: str, public: set[str], neighbors: Graph, seen: set[str]) -> list[str]:
    pending, members = [start], list[str]()
    seen.add(start)
    while pending:
        current = pending.pop()
        members.extend((current,) if current in public else ())
        next_nodes = neighbors[current] - seen
        seen.update(next_nodes)
        pending.extend(next_nodes)
    return members


def _disjoint_group_count(dir_sets: list[set[str]]) -> int:
    merged: list[set[str]] = []
    for dirs in dir_sets:
        hit = [group for group in merged if not group.isdisjoint(dirs)]
        merged = [group for group in merged if group.isdisjoint(dirs)] + [set(dirs).union(*hit)]
    return len(merged)


def _coimports(
    path: str, public: set[str], neighbors: Graph, incoming: Edges, sources: Sources, cache: EdgeCache
) -> Graph | None:
    stem, by_importer = PurePosixPath(path).stem, defaultdict[str, set[str]](set)
    for edge in incoming:
        if (symbols := _edge_symbols(edge, public, stem, sources, cache)) is None:
            return None
        by_importer[edge.source].update(symbols)
    consumers: Graph = defaultdict(set)
    for importer, symbols in by_importer.items():
        ordered, parent = sorted(symbols), os.path.dirname(importer) or "."
        _link_all(neighbors, ordered[0], set(ordered[1:])) if len(ordered) > 1 else None
        for symbol in ordered:
            consumers[symbol].add(parent)
    return consumers


def _module_finding(path: str, sources: Sources, incoming: Edges, cache: EdgeCache) -> Finding | None:
    if len(incoming) < MIN_CLUSTERS or len({os.path.dirname(e.source) or "." for e in incoming}) < MIN_CLUSTERS:
        return None
    text = sources[path].text
    public, neighbors = _python_symbol_graph(path, text) if path.endswith(PYTHON_SUFFIX) else _script_symbol_graph(text)
    if len(public) < MIN_PUBLIC_SYMBOLS:
        return None
    if (consumers := _coimports(path, public, neighbors, incoming, sources, cache)) is None:
        return None
    seen: set[str] = set()
    walked = [_walk_component(sym, public, neighbors, seen) for sym in sorted(public) if sym not in seen]
    dir_sets = [d for c in walked if len(c) >= MIN_CLUSTER_SIZE and (d := set().union(*(consumers[s] for s in c)))]
    if (groups := _disjoint_group_count(dir_sets)) < MIN_CLUSTERS:
        return None
    msg = f"module '{path}' holds {groups} unrelated symbol groups used by disjoint directories; split into focused modules"
    return Finding(path, 1, CHECK_ID, Severity.ERROR if groups >= ERROR_CLUSTERS else Severity.WARNING, msg)


def check_module_cohesion(paths: list[str]) -> list[Finding]:
    sources, edges = repository_import_graph(paths)
    excluded = pure_barrels(sources) | {p for p in sources if is_test_path(PurePosixPath(p))}
    incoming: dict[str, Edges] = defaultdict(list)
    for e in edges:
        if e.source != e.target and e.source not in excluded:
            incoming[e.target].append(e)
    cache: EdgeCache = ({}, {})
    return [
        f
        for p in sorted(set(paths))
        if p in sources and p not in excluded and not p.endswith((PACKAGE_INIT, TYPE_DECLARATION_SUFFIX))
        if (f := _module_finding(p, sources, incoming[p], cache)) is not None
    ]


CHECK = PathCheck(CHECK_ID, "Mixed-Concern Modules", SUMMARY, check_module_cohesion)
