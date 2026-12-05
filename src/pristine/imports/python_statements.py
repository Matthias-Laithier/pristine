import ast
import threading
import unicodedata
from collections.abc import Iterator
from dataclasses import dataclass

DYNAMIC_IMPORT_FUNCTIONS = frozenset({"import_module", "__import__"})
IDENTIFIER_NORMALIZATION = "NFKC"
UNPARSABLE_SOURCE_ERRORS = (SyntaxError, ValueError, RecursionError, MemoryError)
WILDCARD = "*"
_BODY_ONLY_NODES = (
    ast.Module,
    ast.Interactive,
    ast.FunctionDef,
    ast.AsyncFunctionDef,
    ast.ClassDef,
    ast.With,
    ast.AsyncWith,
    ast.ExceptHandler,
    ast.match_case,
)
_BODY_ORELSE_NODES = (ast.If, ast.For, ast.AsyncFor, ast.While)
_TRY_NODES = (ast.Try, ast.TryStar)
_CONTAINER_TYPES: frozenset[type[ast.AST]] = frozenset((*_BODY_ONLY_NODES, *_BODY_ORELSE_NODES, *_TRY_NODES, ast.Match))


@dataclass(frozen=True, slots=True)
class PythonImport:
    line: int
    level: int
    module: str
    names: tuple[str, ...]


class _ImportSessionCache:
    def __init__(self) -> None:
        self._lock = threading.RLock()
        self._active = 0
        self._cache: dict[str, tuple[PythonImport, ...]] = {}

    def enter(self) -> None:
        with self._lock:
            self._active += 1

    def exit(self) -> None:
        with self._lock:
            self._active = max(0, self._active - 1)
            if self._active == 0:
                self._cache.clear()

    def get(self, text: str) -> tuple[PythonImport, ...] | None:
        with self._lock:
            return self._cache.get(text) if self._active else None

    def put(self, text: str, imports: tuple[PythonImport, ...]) -> None:
        with self._lock:
            if self._active:
                self._cache[text] = imports


_IMPORT_CACHE = _ImportSessionCache()


def enter_import_cache() -> None:
    _IMPORT_CACHE.enter()


def exit_import_cache() -> None:
    _IMPORT_CACHE.exit()


def seed_import_cache(text: str, imports: tuple[PythonImport, ...]) -> None:
    _IMPORT_CACHE.put(text, imports)


def parse_python_ast(text: str) -> ast.Module | None:
    try:
        return ast.parse(text)
    except UNPARSABLE_SOURCE_ERRORS:
        return None


def read_import(node: ast.Import) -> Iterator[PythonImport]:
    yield from (PythonImport(node.lineno, 0, alias.name, ()) for alias in node.names)


def read_import_from(node: ast.ImportFrom) -> Iterator[PythonImport]:
    names = tuple(alias.name for alias in node.names if alias.name != WILDCARD)
    yield PythonImport(node.lineno, node.level, node.module or "", names)


def called_name(call: ast.Call) -> str | None:
    if isinstance(call.func, ast.Attribute):
        return call.func.attr
    return call.func.id if isinstance(call.func, ast.Name) else None


def literal_module_argument(call: ast.Call) -> str | None:
    if not call.args or not isinstance(call.args[0], ast.Constant):
        return None
    module = call.args[0].value
    return module if isinstance(module, str) and module and not module.startswith(".") else None


def read_dynamic_import(node: ast.Call) -> Iterator[PythonImport]:
    module = literal_module_argument(node) if called_name(node) in DYNAMIC_IMPORT_FUNCTIONS else None
    if module is not None:
        yield PythonImport(node.lineno, 0, module, ())


def statement_imports(node: ast.AST) -> Iterator[PythonImport]:
    if isinstance(node, ast.Import):
        return read_import(node)
    if isinstance(node, ast.ImportFrom):
        return read_import_from(node)
    return read_dynamic_import(node) if isinstance(node, ast.Call) else iter(())


def _push_nested(node: ast.AST, pending: list[ast.AST]) -> None:
    if isinstance(node, _BODY_ONLY_NODES):
        pending.extend(node.body)
    elif isinstance(node, _BODY_ORELSE_NODES):
        pending.extend(node.body)
        pending.extend(node.orelse)
    elif isinstance(node, _TRY_NODES):
        pending.extend(node.body)
        pending.extend(node.orelse)
        pending.extend(node.finalbody)
        pending.extend(node.handlers)
    elif isinstance(node, ast.Match):
        pending.extend(node.cases)


def _from_import(node: ast.ImportFrom) -> PythonImport:
    names = tuple(alias.name for alias in node.names if alias.name != WILDCARD)
    return PythonImport(node.lineno, node.level, node.module or "", names)


def _extract_statement_imports(tree: ast.AST) -> list[PythonImport]:
    found: list[PythonImport] = []
    pending: list[ast.AST] = [tree]
    containers = _CONTAINER_TYPES
    while pending:
        node = pending.pop()
        node_type = type(node)
        if node_type is ast.ImportFrom and isinstance(node, ast.ImportFrom):
            found.append(_from_import(node))
        elif node_type is ast.Import and isinstance(node, ast.Import):
            found.extend(read_import(node))
        elif node_type in containers:
            _push_nested(node, pending)
    return found


def may_import_dynamically(text: str) -> bool:
    identifiers = text if text.isascii() else unicodedata.normalize(IDENTIFIER_NORMALIZATION, text)
    return any(function in identifiers for function in DYNAMIC_IMPORT_FUNCTIONS)


def may_have_imports(text: str) -> bool:
    return "import" in text or (not text.isascii() and may_import_dynamically(text))


def python_imports(text: str, tree: ast.Module | None = None) -> list[PythonImport]:
    if not may_have_imports(text):
        return []
    cached = _IMPORT_CACHE.get(text)
    if cached is not None:
        return list(cached)
    parsed = parse_python_ast(text) if tree is None else tree
    if parsed is None:
        _IMPORT_CACHE.put(text, ())
        return []
    if may_import_dynamically(text):
        found = [item for node in ast.walk(parsed) for item in statement_imports(node)]
    else:
        found = _extract_statement_imports(parsed)
    _IMPORT_CACHE.put(text, tuple(found))
    return found
