import ast
import hashlib

from pristine.checks.core.readability.function_clones.bodies import (
    EXEMPT_DECORATORS,
    FUNCTION_NODES,
    FunctionNode,
    expression_name,
)
from pristine.checks.core.readability.structural_clones.python_scope import (
    COMPREHENSION_NODES,
    PythonScope,
    arg_names,
    collect_target_names,
    function_scope,
    iter_functions,
    qualifies_complexity,
    signature_header,
)
from pristine.checks.core.readability.structural_clones.records import ScopeCounter, encode_record


class _PyEmitter:
    __slots__ = ("counter", "out", "seen", "used")

    def __init__(self, header: str) -> None:
        self.counter = ScopeCounter()
        self.out = [header]
        self.used: list[str] = []
        self.seen: set[str] = set()

    def _bound(self, name: str | None, scope: PythonScope | None) -> None:
        if name is None:
            self.out.append("N")
            return
        slot = None if scope is None else scope.resolve(name, self.used, self.seen)
        self.out.append(f"V:{slot}" if slot is not None else f"F:{name}")

    def _comprehension(
        self, node: ast.ListComp | ast.SetComp | ast.DictComp | ast.GeneratorExp, scope: PythonScope | None
    ) -> None:
        self.out.append(f"({type(node).__name__}")
        self.emit(node.generators[0].iter, scope)
        targets = {name for gen in node.generators for name in collect_target_names(gen.target)}
        child = PythonScope(self.counter.next_id(), {}, frozenset(targets), frozenset(), scope)
        for index, gen in enumerate(node.generators):
            self.out.append(f"(G:{gen.is_async}")
            self.emit(gen.target, child)
            if index > 0:
                self.emit(gen.iter, child)
            for cond in gen.ifs:
                self.emit(cond, child)
            self.out.append(")")
        if isinstance(node, ast.DictComp):
            self.emit(node.key, child)
            if node.value is not None:
                self.emit(node.value, child)
        else:
            self.emit(node.elt, child)
        self.out.append(")")

    def _nested_function(self, node: FunctionNode, scope: PythonScope | None) -> None:
        self.out.append(f"({type(node).__name__}:{signature_header(node)}")
        self._bound(node.name, scope)
        for item in (*node.decorator_list, *node.args.defaults, *(d for d in node.args.kw_defaults if d is not None)):
            self.emit(item, scope)
        if node.returns is not None:
            self.emit(node.returns, scope)
        body = node.body[1:] if ast.get_docstring(node, clean=False) is not None else node.body
        child = function_scope(node, body, scope, self.counter)
        for stmt in body:
            self.emit(stmt, child)
        self.out.append(")")

    def _lambda(self, node: ast.Lambda, scope: PythonScope | None) -> None:
        self.out.append("(Lambda")
        for default in (*node.args.defaults, *(d for d in node.args.kw_defaults if d is not None)):
            self.emit(default, scope)
        scope_id = self.counter.next_id()
        params = {name: f"S{scope_id}:p{index}" for index, name in enumerate(arg_names(node.args))}
        self.emit(node.body, PythonScope(scope_id, params, frozenset(), frozenset(), scope))
        self.out.append(")")

    def _class(self, node: ast.ClassDef, scope: PythonScope | None) -> None:
        self.out.append("(ClassDef")
        self._bound(node.name, scope)
        for item in (*node.decorator_list, *node.bases, *node.keywords):
            self.emit(item, scope)
        for stmt in node.body:
            self.emit(stmt, None)
        self.out.append(")")

    def _field(self, value: object, scope: PythonScope | None) -> None:
        if isinstance(value, ast.AST):
            self.emit(value, scope)
        elif isinstance(value, list):
            self.out.append("[")
            for item in value:
                self._field(item, scope)
            self.out.append("]")
        else:
            self.out.append(f"S:{type(value).__name__}:{value!r}")

    def _special(self, node: ast.AST, scope: PythonScope | None) -> bool:
        if isinstance(node, ast.Name):
            self._bound(node.id, scope)
            self.out.append(f":{type(node.ctx).__name__}")
        elif isinstance(node, ast.Constant):
            self.out.append(f"C:{type(node.value).__name__}:{node.value!r}")
        elif isinstance(node, FUNCTION_NODES):
            self._nested_function(node, scope)
        elif isinstance(node, ast.Lambda):
            self._lambda(node, scope)
        elif isinstance(node, COMPREHENSION_NODES):
            self._comprehension(node, scope)
        elif isinstance(node, ast.ClassDef):
            self._class(node, scope)
        else:
            return False
        return True

    def emit(self, node: ast.AST, scope: PythonScope | None) -> None:
        if self._special(node, scope):
            return
        self.out.append(f"({type(node).__name__}")
        for field in node._fields:
            value = getattr(node, field)
            if (
                isinstance(node, (ast.ExceptHandler, ast.MatchAs, ast.MatchStar))
                and field == "name"
                or isinstance(node, ast.MatchMapping)
                and field == "rest"
            ):
                self._bound(value, scope)
            else:
                self._field(value, scope)
        self.out.append(")")


def _structural_record(function: FunctionNode) -> tuple[int, str] | None:
    if any(expression_name(decorator) in EXEMPT_DECORATORS for decorator in function.decorator_list):
        return None
    statements = function.body[1:] if ast.get_docstring(function, clean=False) is not None else function.body
    if not qualifies_complexity(statements):
        return None
    emitter = _PyEmitter(signature_header(function))
    scope = function_scope(function, statements, None, emitter.counter)
    try:
        for stmt in statements:
            emitter.emit(stmt, scope)
    except RecursionError:
        return None
    structural_hash = hashlib.sha256("\x00".join(emitter.out).encode()).hexdigest()
    exact_hash = hashlib.sha256("\n".join(map(ast.dump, statements)).encode()).hexdigest()
    return encode_record(function.lineno, structural_hash, exact_hash, function.name, tuple(emitter.used))


def python_structural_records(tree: ast.Module) -> tuple[tuple[int, str], ...]:
    records = [_structural_record(fn) for fn in iter_functions(tree.body)]
    return tuple(record for record in records if record is not None)
