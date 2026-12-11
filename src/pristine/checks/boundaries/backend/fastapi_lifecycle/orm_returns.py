from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.backend.fastapi_lifecycle.lifespan import SCOPE_BREAK
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, owned_nodes, subtree_nodes
from pristine.syntax.python_calls import keyword_values, positional_arguments

ORM_SCALAR_METHODS = frozenset({"scalar", "scalar_one", "scalar_one_or_none"})
ORM_RETURN_TOKENS = (".get(", ".scalar(", ".scalars(", ".scalar_one(", ".scalar_one_or_none(")
SESSION_NAMES = frozenset({"session", "db", "db_session", "async_session"})
SESSION_TYPES = frozenset({"Session", "AsyncSession"})
SA_BASES = frozenset({"Base", "DeclarativeBase", "AsyncAttrs", "SQLModel"})
ORM_MSG = (
    "returning ORM models directly without response_model risks MissingGreenlet lazy loads and leaking internal "
    "columns; serialize via a Pydantic response model"
)


def _unwrap_expr(node: Node | None) -> Node | None:
    while node is not None and node.type in {"await", "parenthesized_expression"} and node.named_children:
        node = node.named_children[0]
    return node


def _has_response_model(route_decs: list[Node]) -> bool:
    for expr in route_decs:
        args = expr.child_by_field_name("arguments") if expr.type == "call" else None
        if args is None:
            continue
        rm = keyword_values(args.named_children).get("response_model")
        if rm is not None and rm.type != "none":
            return True
    return False


def _orm_model_names(parsed: ParsedFile, body: Node) -> set[str]:
    names = {
        cls_name
        for d in parsed.nodes_of("class_definition")
        if (bases := d.child_by_field_name("superclasses")) is not None
        and any((parsed.text_of(b) or "").rsplit(".", 1)[-1] in SA_BASES for b in bases.named_children)
        and (cls_name := parsed.text_of(d.child_by_field_name("name"))) is not None
    }
    for node in owned_nodes(body, SCOPE_BREAK):
        args = node.child_by_field_name("arguments") if node.type == "call" else None
        if args is None:
            continue
        tail = callee_of(node).rsplit(".", 1)[-1]
        pos = positional_arguments(args.named_children) if tail in {"get", "select"} else []
        if pos and pos[0].type == "identifier" and (m := parsed.text_of(pos[0])) is not None:
            names.add(m)
    return names


def _is_unsafe_return_type(parsed: ParsedFile, fn: Node, body: Node) -> bool:
    ret = fn.child_by_field_name("return_type")
    if ret is None:
        return True
    ret_names = {name for n in subtree_nodes(ret) if n.type == "identifier" and (name := parsed.text_of(n)) is not None}
    return "Any" in ret_names or bool(ret_names & _orm_model_names(parsed, body))


def _is_orm_result_call(parsed: ParsedFile, expr: Node | None, session_vars: frozenset[str]) -> bool:
    call = _unwrap_expr(expr)
    fn = call.child_by_field_name("function") if call is not None and call.type == "call" else None
    if fn is None or fn.type != "attribute":
        return False
    method = parsed.text_of(fn.child_by_field_name("attribute")) or ""
    if method in ORM_SCALAR_METHODS:
        return True
    obj = _unwrap_expr(fn.child_by_field_name("object"))
    if method == "all" and obj is not None and obj.type == "call":
        return callee_of(obj).rsplit(".", 1)[-1] == "scalars"
    if method == "get":
        return (parsed.text_of(obj) or "").rsplit(".", 1)[-1] in session_vars
    return False


def _update_orm_vars(parsed: ParsedFile, node: Node, session_vars: frozenset[str], orm_vars: set[str]) -> None:
    left = node.child_by_field_name("left")
    if left is None or left.type != "identifier" or (var := parsed.text_of(left)) is None:
        return
    if _is_orm_result_call(parsed, node.child_by_field_name("right"), session_vars):
        orm_vars.add(var)
    else:
        orm_vars.discard(var)


def orm_return_findings(
    parsed: ParsedFile,
    fn: Node,
    body: Node,
    route_decs: list[Node],
    params: list[tuple[str, set[str], Node | None]],
    check_id: str,
) -> Iterator[Finding]:
    if (
        "sqlalchemy" not in parsed.text
        or _has_response_model(route_decs)
        or not _is_unsafe_return_type(parsed, fn, body)
    ):
        return
    session_vars = SESSION_NAMES | {n for n, t, _ in params if n and (t & SESSION_TYPES)}
    orm_vars: set[str] = set()
    for node in owned_nodes(body, SCOPE_BREAK):
        if node.type == "assignment":
            _update_orm_vars(parsed, node, session_vars, orm_vars)
            continue
        if node.type != "return_statement" or not node.named_children:
            continue
        val = _unwrap_expr(node.named_children[0])
        is_orm = _is_orm_result_call(parsed, val, session_vars) or (
            val is not None and val.type == "identifier" and (parsed.text_of(val) or "") in orm_vars
        )
        if is_orm:
            yield Finding(parsed.path, line_of(node), check_id, Severity.WARNING, ORM_MSG)
