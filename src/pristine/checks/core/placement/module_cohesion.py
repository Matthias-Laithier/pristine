import ast
import re
from collections import defaultdict
from pathlib import PurePosixPath

from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import is_test_path
from pristine.imports.barrels import is_pure_barrel
from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.python_statements import PythonImport, python_imports
from pristine.imports.repository import repository_import_graph
from pristine.reports.findings import Finding, Severity
from pristine.syntax.match_groups import group_text

CHECK_ID = "STR-19"
MIN_PUBLIC_SYMBOLS, MIN_CLUSTER_SIZE, MIN_CLUSTERS, ERROR_CLUSTERS, MAX_IMPORT_LINES = 4, 2, 2, 3, 20
PYTHON_SUFFIX, PACKAGE_INIT, TYPE_DECLARATION_SUFFIX = ".py", "__init__.py", ".d.ts"
UNPARSABLE_ERRORS = (SyntaxError, ValueError, RecursionError, MemoryError)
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

type Graph = dict[str, set[str]]
type Sources = dict[str, SourceFile]
type Edges = list[ImportEdge]
type ImportCache = dict[str, dict[int, list[PythonImport]]]


def _assigned_names(stmt: ast.stmt) -> list[str]:
    if isinstance(stmt, DEF_NODES):
        return [stmt.name]
    if isinstance(stmt, ast.Assign):
        return [target.id for target in stmt.targets if isinstance(target, ast.Name)]
    target = stmt.target if isinstance(stmt, ast.AnnAssign) else stmt.name if isinstance(stmt, ast.TypeAlias) else None
    return [target.id] if isinstance(target, ast.Name) else []


def _link_all(neighbors: Graph, node: str, targets: set[str]) -> None:
    for target in targets:
        neighbors[node].add(target)
        neighbors[target].add(node)


def _python_symbol_graph(text: str) -> tuple[set[str], Graph]:
    try:
        module = ast.parse(text)
    except UNPARSABLE_ERRORS:
        return set(), {}
    public = {stmt.name for stmt in module.body if isinstance(stmt, DEF_NODES) and not stmt.name.startswith("_")}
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


def _script_symbol_graph(text: str) -> tuple[set[str], Graph]:
    cleaned = SCRIPT_NOISE.sub(lambda match: "\n" * match.group(0).count("\n"), text)
    matches = [(m, name) for m in SCRIPT_DECL.finditer(cleaned) if (name := group_text(m, "name")) is not None]
    public = {name for match, name in matches if group_text(match, "export") is not None}
    if len(public) < MIN_PUBLIC_SYMBOLS:
        return set(), {}
    all_names = {name for _, name in matches}
    neighbors: Graph = defaultdict(set)
    for index, (match, name) in enumerate(matches):
        end = matches[index + 1][0].start() if index + 1 < len(matches) else len(cleaned)
        _link_all(neighbors, name, set(IDENTIFIERS.findall(cleaned[match.start() : end])) & all_names - {name})
    return public, neighbors


def _cached_imports(source: str, text: str, cache: ImportCache) -> dict[int, list[PythonImport]]:
    if source in cache:
        return cache[source]
    grouped: dict[int, list[PythonImport]] = defaultdict(list)
    for stmt in python_imports(text):
        grouped[stmt.line].append(stmt)
    cache[source] = grouped
    return grouped


def _edge_symbols(
    edge: ImportEdge, public: set[str], stem: str, sources: Sources, cache: ImportCache
) -> set[str] | None:
    if not edge.target.endswith(PYTHON_SUFFIX):
        lines = sources[edge.source].text.splitlines()
        match = SCRIPT_NAMED_IMPORT.match("\n".join(lines[max(edge.line - 1, 0) : edge.line - 1 + MAX_IMPORT_LINES]))
        if match is None or (raw := group_text(match, "names")) is None:
            return None
        specs = [SCRIPT_SPEC_TRIM.match(spec.strip()) for spec in raw.split(",")]
        return {name for found in specs if found is not None and (name := group_text(found, 1)) is not None} & public
    imported: set[str] = set()
    for stmt in _cached_imports(edge.source, sources[edge.source].text, cache).get(edge.line, ()):
        if matched := set(stmt.names) & public:
            imported.update(matched)
        elif not stmt.names or stem in stmt.names:
            return None
    return imported


def _walk_component(start: str, public: set[str], neighbors: Graph, seen: set[str]) -> list[str]:
    pending, members = [start], list[str]()
    while pending:
        current = pending.pop()
        if current in seen:
            continue
        seen.add(current)
        if current in public:
            members.append(current)
        pending.extend(neighbors[current] - seen)
    return members


def _disjoint_group_count(dir_sets: list[set[str]]) -> int:
    merged: list[set[str]] = []
    for dirs in dir_sets:
        hit = [group for group in merged if not group.isdisjoint(dirs)]
        merged = [group for group in merged if group.isdisjoint(dirs)] + [set(dirs).union(*hit)]
    return len(merged)


def _coimports(
    path: str, public: set[str], neighbors: Graph, incoming: Edges, sources: Sources, cache: ImportCache
) -> Graph | None:
    by_importer: Graph = defaultdict(set)
    for edge in incoming:
        if (symbols := _edge_symbols(edge, public, PurePosixPath(path).stem, sources, cache)) is None:
            return None
        by_importer[edge.source].update(symbols)
    consumers: Graph = defaultdict(set)
    for importer, symbols in by_importer.items():
        ordered = sorted(symbols)
        if len(ordered) > 1:
            _link_all(neighbors, ordered[0], set(ordered[1:]))
        if is_test_path(PurePosixPath(importer)):
            continue
        for symbol in ordered:
            consumers[symbol].add(str(PurePosixPath(importer).parent))
    return consumers


def _module_finding(path: str, sources: Sources, incoming: Edges, cache: ImportCache) -> Finding | None:
    text = sources[path].text
    public, neighbors = _python_symbol_graph(text) if path.endswith(PYTHON_SUFFIX) else _script_symbol_graph(text)
    if len(public) < MIN_PUBLIC_SYMBOLS or not incoming:
        return None
    if (consumers := _coimports(path, public, neighbors, incoming, sources, cache)) is None:
        return None
    seen: set[str] = set()
    walked = [_walk_component(sym, public, neighbors, seen) for sym in sorted(public) if sym not in seen]
    dir_sets = [
        d for comp in walked if len(comp) >= MIN_CLUSTER_SIZE and (d := set().union(*(consumers[s] for s in comp)))
    ]
    if (groups := _disjoint_group_count(dir_sets)) < MIN_CLUSTERS:
        return None
    msg = f"module '{path}' holds {groups} unrelated symbol groups used by disjoint directories; split into focused modules"
    return Finding(path, 1, CHECK_ID, Severity.ERROR if groups >= ERROR_CLUSTERS else Severity.WARNING, msg)


def check_module_cohesion(paths: list[str]) -> list[Finding]:
    sources, edges = repository_import_graph(paths)
    barrels = {path for path, source in sources.items() if is_pure_barrel(path, source.text)}
    incoming: dict[str, Edges] = defaultdict(list)
    for edge in edges:
        if edge.source != edge.target and edge.source not in barrels:
            incoming[edge.target].append(edge)
    cache: ImportCache = {}
    findings: list[Finding] = []
    for path in sorted(set(paths)):
        skip = path not in sources or path in barrels or path.endswith((PACKAGE_INIT, TYPE_DECLARATION_SUFFIX))
        if skip or is_test_path(PurePosixPath(path)):
            continue
        if (finding := _module_finding(path, sources, incoming[path], cache)) is not None:
            findings.append(finding)
    return findings


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Mixed-Concern Modules",
    summary=(
        "Production modules with 4+ public top-level symbols whose intra-file and co-import graph splits into "
        "2+ multi-symbol clusters consumed by disjoint directories (warning for 2 groups, error for 3+)."
    ),
    run=check_module_cohesion,
)
