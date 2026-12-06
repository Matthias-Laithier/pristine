import ast
import threading
import unicodedata
from collections import deque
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
_LEAF_AST_TYPES: frozenset[type[ast.AST]] = frozenset(
    (ast.Name, ast.Constant, ast.Load, ast.Store, ast.Del, ast.alias, ast.arg)
)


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
enter_import_cache = _IMPORT_CACHE.enter
exit_import_cache = _IMPORT_CACHE.exit
seed_import_cache = _IMPORT_CACHE.put


def parse_python_ast(text: str) -> ast.Module | None:
    try:
        return ast.parse(text)
    except UNPARSABLE_SOURCE_ERRORS:
        return None


def called_name(call: ast.Call) -> str | None:
    if isinstance(call.func, ast.Attribute):
        return call.func.attr
    return call.func.id if isinstance(call.func, ast.Name) else None


def literal_module_argument(call: ast.Call) -> str | None:
    if not call.args or not isinstance(call.args[0], ast.Constant):
        return None
    module = call.args[0].value
    return module if isinstance(module, str) and module and not module.startswith(".") else None


def _push_nested(node: ast.AST, pending: list[ast.AST]) -> None:
    if isinstance(node, _BODY_ONLY_NODES):
        pending.extend(node.body)
    elif isinstance(node, _BODY_ORELSE_NODES):
        pending.extend(node.body)
        if node.orelse:
            pending.extend(node.orelse)
    elif isinstance(node, _TRY_NODES):
        pending.extend(node.body)
        if node.orelse:
            pending.extend(node.orelse)
        if node.finalbody:
            pending.extend(node.finalbody)
        pending.extend(node.handlers)
    elif isinstance(node, ast.Match):
        pending.extend(node.cases)


def _from_import(node: ast.ImportFrom) -> PythonImport:
    aliases = node.names
    if len(aliases) == 1:
        first = aliases[0].name
        names: tuple[str, ...] = () if first == WILDCARD else (first,)
    else:
        names = tuple([alias.name for alias in aliases if alias.name != WILDCARD])
    return PythonImport(node.lineno, node.level, node.module or "", names)


def _append_import(node: ast.Import, found: list[PythonImport]) -> None:
    lineno, py_imp = node.lineno, PythonImport
    found.extend(py_imp(lineno, 0, alias.name, ()) for alias in node.names)


def _extract_statement_imports(tree: ast.AST) -> list[PythonImport]:
    found: list[PythonImport] = []
    append = found.append
    pending: list[ast.AST] = list(tree.body) if isinstance(tree, ast.Module) else [tree]
    pop, containers = pending.pop, _CONTAINER_TYPES
    while pending:
        node = pop()
        if isinstance(node, ast.ImportFrom):
            append(_from_import(node))
        elif isinstance(node, ast.Import):
            _append_import(node, found)
        elif type(node) in containers:
            _push_nested(node, pending)
    return found


def _extend_ast_nodes(items: list[object], todo: deque[ast.AST]) -> None:
    skip, ast_cls = _LEAF_AST_TYPES, ast.AST
    todo.extend(item for item in items if isinstance(item, ast_cls) and type(item) not in skip)


def _enqueue_children(node: ast.AST, todo: deque[ast.AST]) -> None:
    skip, ast_cls, list_cls, push = _LEAF_AST_TYPES, ast.AST, list, todo.append
    for field in node._fields:
        val = getattr(node, field, None)
        if type(val) is list_cls:
            _extend_ast_nodes(val, todo)
        elif isinstance(val, ast_cls) and type(val) not in skip:
            push(val)


def _extract_dynamic_imports(tree: ast.AST) -> list[PythonImport]:
    found: list[PythonImport] = []
    append, py_imp = found.append, PythonImport
    todo: deque[ast.AST] = deque([tree])
    popleft = todo.popleft
    while todo:
        node = popleft()
        if isinstance(node, ast.ImportFrom):
            append(_from_import(node))
            continue
        if isinstance(node, ast.Import):
            _append_import(node, found)
            continue
        if (
            isinstance(node, ast.Call)
            and called_name(node) in DYNAMIC_IMPORT_FUNCTIONS
            and (module := literal_module_argument(node)) is not None
        ):
            append(py_imp(node.lineno, 0, module, ()))
        _enqueue_children(node, todo)
    return found


def may_import_dynamically(text: str) -> bool:
    if "import_module" in text or "__import__" in text:
        return True
    normalized = "" if text.isascii() else unicodedata.normalize(IDENTIFIER_NORMALIZATION, text)
    return "import_module" in normalized or "__import__" in normalized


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
    found = _extract_dynamic_imports(parsed) if may_import_dynamically(text) else _extract_statement_imports(parsed)
    _IMPORT_CACHE.put(text, tuple(found))
    return found
