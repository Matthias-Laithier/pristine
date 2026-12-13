import ast
from collections.abc import Iterable, Iterator

from pristine.checks.core.readability.function_clones.bodies import (
    BLOCK_FIELDS,
    FUNCTION_NODES,
    FunctionNode,
    expression_name,
)
from pristine.checks.core.readability.structural_clones.records import (
    MINIMUM_FLAT_STATEMENTS,
    MINIMUM_STATEMENTS,
    ScopeCounter,
)

CONTROL_FLOW_NODES = (ast.If, ast.For, ast.AsyncFor, ast.While, ast.Try, ast.TryStar, ast.Match, ast.IfExp)
COMPREHENSION_NODES = (ast.ListComp, ast.SetComp, ast.DictComp, ast.GeneratorExp)


class PythonScope:
    __slots__ = ("assigned", "locals_pool", "params", "parent", "scope_id", "verbatim")

    def __init__(
        self,
        scope_id: int,
        params: dict[str, str],
        locals_pool: frozenset[str],
        verbatim: frozenset[str],
        parent: PythonScope | None,
    ) -> None:
        self.scope_id = scope_id
        self.params = params
        self.locals_pool = locals_pool
        self.verbatim = verbatim
        self.parent = parent
        self.assigned: dict[str, str] = {}

    def resolve(self, name: str, used: list[str], seen: set[str]) -> str | None:
        if name in self.verbatim:
            return None
        slot = self.params.get(name)
        if slot is None and name in self.locals_pool:
            slot = self.assigned.get(name)
            if slot is None:
                slot = f"S{self.scope_id}:v{len(self.assigned)}"
                self.assigned[name] = slot
        if slot is None:
            return None if self.parent is None else self.parent.resolve(name, used, seen)
        if slot not in seen:
            seen.add(slot)
            used.append(name)
        return slot


def arg_names(args: ast.arguments) -> list[str]:
    names = [arg.arg for arg in (*args.posonlyargs, *args.args)]
    if args.vararg is not None:
        names.append(args.vararg.arg)
    names.extend(arg.arg for arg in args.kwonlyargs)
    if args.kwarg is not None:
        names.append(args.kwarg.arg)
    return names


def signature_header(function: FunctionNode) -> str:
    args = function.args
    kind = "async" if isinstance(function, ast.AsyncFunctionDef) else "sync"
    return (
        f"{kind}:{len(args.posonlyargs)}:{len(args.args)}:"
        f"{int(args.vararg is not None)}:{len(args.kwonlyargs)}:{int(args.kwarg is not None)}"
    )


def _nested_statements(node: ast.AST) -> Iterator[ast.AST]:
    for field in BLOCK_FIELDS:
        yield from (child for child in getattr(node, field, ()) if isinstance(child, ast.AST))


def _is_protocol(node: ast.AST) -> bool:
    return isinstance(node, ast.ClassDef) and any(expression_name(base) == "Protocol" for base in node.bases)


def iter_functions(nodes: Iterable[ast.AST]) -> Iterator[FunctionNode]:
    for node in nodes:
        if _is_protocol(node):
            continue
        if isinstance(node, FUNCTION_NODES):
            yield node
        else:
            yield from iter_functions(_nested_statements(node))


def qualifies_complexity(statements: list[ast.stmt]) -> bool:
    stmt_count, has_branch = 0, False
    pending: list[ast.AST] = list(statements)
    while pending:
        node = pending.pop()
        if isinstance(node, ast.stmt):
            stmt_count += 1
        if isinstance(node, CONTROL_FLOW_NODES):
            has_branch = True
        if (has_branch and stmt_count >= MINIMUM_STATEMENTS) or stmt_count >= MINIMUM_FLAT_STATEMENTS:
            return True
        if not isinstance(node, (*FUNCTION_NODES, ast.ClassDef)):
            pending.extend(ast.iter_child_nodes(node))
    return False


def collect_target_names(target: ast.AST) -> set[str]:
    names: set[str] = set()
    pending = [target]
    while pending:
        node = pending.pop()
        if isinstance(node, ast.Name):
            names.add(node.id)
        elif isinstance(node, (ast.Tuple, ast.List, ast.Starred)):
            pending.extend(ast.iter_child_nodes(node))
    return names


def _collect_comp_walrus(comp: ast.AST, out: set[str]) -> None:
    pending = [comp]
    while pending:
        node = pending.pop()
        if isinstance(node, ast.NamedExpr):
            out.add(node.target.id)
        if not isinstance(node, (*FUNCTION_NODES, ast.ClassDef, ast.Lambda)):
            pending.extend(ast.iter_child_nodes(node))


def _record_local_binding(node: ast.AST, locals_found: set[str], nonlocals: set[str], verbatim: set[str]) -> bool:
    if isinstance(node, ast.Global):
        verbatim.update(node.names)
        return True
    if isinstance(node, ast.Nonlocal):
        nonlocals.update(node.names)
        return True
    if isinstance(node, (ast.Import, ast.ImportFrom)):
        verbatim.update(alias.asname or alias.name.split(".")[0] for alias in node.names)
        return True
    if isinstance(node, ast.Name) and isinstance(node.ctx, ast.Store):
        locals_found.add(node.id)
    elif (isinstance(node, ast.ExceptHandler) and node.name is not None) or (
        isinstance(node, (ast.MatchAs, ast.MatchStar)) and node.name is not None
    ):
        locals_found.add(node.name)
    elif isinstance(node, ast.MatchMapping) and node.rest is not None:
        locals_found.add(node.rest)
    elif isinstance(node, (*FUNCTION_NODES, ast.ClassDef)):
        locals_found.add(node.name)
        return True
    elif isinstance(node, COMPREHENSION_NODES):
        _collect_comp_walrus(node, locals_found)
        return True
    return isinstance(node, ast.Lambda)


def _collect_scope_bindings(nodes: Iterable[ast.AST]) -> tuple[frozenset[str], frozenset[str]]:
    locals_found, nonlocals, verbatim = set[str](), set[str](), set[str]()
    pending: list[ast.AST] = list(nodes)
    while pending:
        node = pending.pop()
        if not _record_local_binding(node, locals_found, nonlocals, verbatim):
            pending.extend(ast.iter_child_nodes(node))
    return frozenset(locals_found - nonlocals - verbatim), frozenset(verbatim)


def function_scope(
    function: FunctionNode, statements: list[ast.stmt], parent: PythonScope | None, counter: ScopeCounter
) -> PythonScope:
    scope_id = counter.next_id()
    params = {name: f"S{scope_id}:p{index}" for index, name in enumerate(arg_names(function.args))}
    locals_pool, verbatim = _collect_scope_bindings(statements)
    return PythonScope(
        scope_id, params, frozenset(locals_pool - params.keys()), frozenset(verbatim - params.keys()), parent
    )
