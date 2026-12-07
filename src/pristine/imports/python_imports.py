import ast
import posixpath
import re
from collections.abc import Callable, Iterable, Iterator, Sequence
from itertools import chain

from pristine.imports.cycles import cyclic_components, dependency_graph
from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.python_modules import PACKAGE_INIT, ModuleIndex, PythonModule, dotted_prefixes, python_module
from pristine.imports.python_statements import WILDCARD, PythonImport, may_have_imports, python_imports

type AstParser = Callable[[str, str], ast.Module | None]

CONTINUED_LINE = r"[^\n;]*(?:\\\n[^\n;]*)*"
IMPORT_CANDIDATES = re.compile(
    r"(?=from|import|__import__)"
    r"(?:from\s+(?P<module>\.*[\w.]*)\s+import\s+(?P<names>\([^)]*\)|" + CONTINUED_LINE + ")"
    r"|import\s+(?P<modules>" + CONTINUED_LINE + ")"
    r"|(?:import_module|__import__)\s*\(\s*['\"](?P<dynamic>[\w.]+)['\"])"
)
LINE_COMMENT = re.compile(r"#[^\n]*")
SEPARATOR_TABLE = str.maketrans("(),\\", ",,,,")
UNKNOWN_LINE = 0


def listed_names(listing: str) -> tuple[str, ...]:
    cleaned = LINE_COMMENT.sub("", listing) if "#" in listing else listing
    entries = (entry.split() for entry in cleaned.translate(SEPARATOR_TABLE).split(","))
    return tuple(words[0] for words in entries if words and words[0] != WILDCARD)


def candidate_imports(text: str) -> Iterator[PythonImport]:
    if "import" not in text:
        return
    for match in IMPORT_CANDIDATES.finditer(text):
        module = match.group("module")
        if module is not None:
            dotted = module.lstrip(".")
            yield PythonImport(UNKNOWN_LINE, len(module) - len(dotted), dotted, listed_names(match.group("names")))
            continue
        modules = match.group("modules")
        listed = listed_names(modules) if modules is not None else (match.group("dynamic"),)
        yield from (PythonImport(UNKNOWN_LINE, 0, name, ()) for name in listed)


def _append_module_edges(
    module: PythonModule, statements: list[PythonImport], index: ModuleIndex, edges: list[ImportEdge]
) -> None:
    src, append, edge_cls = module.path, edges.append, ImportEdge
    by_name, parents, absolute, targets = index.by_name, index.parent_modules, index.absolute, index.targets
    for statement in statements:
        mod = statement.module
        is_simple = statement.level == 0 and (not statement.names or (mod and mod not in parents))
        if is_simple and mod in by_name and (target := absolute(module, mod)) is not None:
            append(edge_cls(src, target, statement.line))
        if is_simple:
            continue
        for target in targets(module, statement):
            append(edge_cls(src, target, statement.line))


def module_edges(index: ModuleIndex, imports: dict[PythonModule, list[PythonImport]]) -> list[ImportEdge]:
    edges: list[ImportEdge] = []
    for module, statements in imports.items():
        _append_module_edges(module, statements, index, edges)
    return edges


def python_modules(paths: Sequence[str], candidates: Iterable[PythonImport]) -> list[PythonModule]:
    package_directories = {
        posixpath.dirname(path) for path in paths if path == PACKAGE_INIT or path.endswith(f"/{PACKAGE_INIT}")
    }
    imported_prefixes = dotted_prefixes(candidates)
    return [
        module for path in paths if (module := python_module(path, package_directories, imported_prefixes)) is not None
    ]


def read_python_edges(files: list[SourceFile]) -> list[ImportEdge]:
    texts = {file.path: file.text for file in files}
    candidates = {path: list(candidate_imports(text)) for path, text in texts.items()}
    modules = python_modules(list(texts), (statement for statements in candidates.values() for statement in statements))
    index = ModuleIndex(modules)
    possible_edges = module_edges(index, {module: candidates[module.path] for module in modules})
    suspects = set().union(*cyclic_components(dependency_graph(possible_edges)))
    if not suspects:
        return []
    exact = {module: python_imports(texts[module.path]) for module in modules if module.path in suspects}
    return module_edges(index, exact)


def _file_imports(path: str, text: str, parse: AstParser | None) -> list[PythonImport]:
    if not may_have_imports(text):
        return []
    if parse is None:
        return python_imports(text)
    tree = parse(path, text)
    return [] if tree is None else python_imports(text, tree=tree)


def read_all_python_edges(
    files: list[SourceFile],
    *,
    parse: AstParser | None = None,
    pre_parsed: dict[str, list[PythonImport]] | None = None,
) -> list[ImportEdge]:
    parsed: dict[str, list[PythonImport]] = {}
    for file in files:
        statements = pre_parsed.get(file.path) if pre_parsed is not None else None
        parsed[file.path] = _file_imports(file.path, file.text, parse) if statements is None else statements
    modules = python_modules(list(parsed), chain.from_iterable(parsed.values()))
    index = ModuleIndex(modules)
    edges: list[ImportEdge] = []
    for module in modules:
        _append_module_edges(module, parsed[module.path], index, edges)
    return edges


def python_external_imports(text: str) -> list[tuple[str, int]]:
    return [
        (statement.module, statement.line)
        for statement in python_imports(text)
        if statement.level == 0 and statement.module
    ]
