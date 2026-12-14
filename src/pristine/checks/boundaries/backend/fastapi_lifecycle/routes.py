from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.backend.fastapi_lifecycle.lifespan import SCOPE_BREAK
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, owned_nodes, subtree_nodes
from pristine.syntax.python_calls import qualified_callee

LEGACY_PARAM_FUNCS = frozenset({"Depends", "Query", "Body", "Path", "Header", "Cookie", "Form", "File"})
BROAD_EXCEPTS = frozenset({"Exception", "BaseException"})
HTTP_EXC_MSG = (
    "broad except Exception catches HTTPException raised in the try block and turns 4xx responses into 500s; "
    "re-raise HTTPException first or catch specific exceptions"
)
LEGACY_MSG = "legacy FastAPI default-argument syntax '= {name}(...)'; use Annotated[T, {name}(...)]"
NO_CONTENT_MSG = "FastAPI 204 No Content route returns a body, which raises a runtime error; return None or Response(status_code=204)"
UPLOAD_GUARDS = ("max_size", "content-length", "content_length")


def type_names(parsed: ParsedFile, node: Node | None) -> set[str]:
    t, nodes = parsed.text_of, () if node is None else subtree_nodes(node)
    return {
        name
        for c in nodes
        if c.type == "identifier"
        and (c.parent is None or c.parent.type != "attribute" or c == c.parent.child_by_field_name("attribute"))
        and (name := t(c)) is not None
    }


def param_info(parsed: ParsedFile, param: Node) -> tuple[str, set[str], Node | None]:
    name = param.child_by_field_name("name")
    if name is None and param.type == "typed_parameter":
        name = next((c for c in param.named_children if c.type == "identifier"), None)
    return (
        parsed.text_of(name) or "",
        type_names(parsed, param.child_by_field_name("type")),
        param.child_by_field_name("value"),
    )


def _raises_http_exception(parsed: ParsedFile, try_body: Node | None) -> bool:
    if try_body is None:
        return False
    for node in owned_nodes(try_body, SCOPE_BREAK):
        if node.type != "raise_statement" or not node.named_children:
            continue
        expr = node.named_children[0]
        target = callee_of(expr) if expr.type == "call" else (parsed.text_of(expr) or "")
        if target.rsplit(".", 1)[-1] == "HTTPException":
            return True
    return False


def _except_names(parsed: ParsedFile, clause: Node) -> tuple[bool, set[str]]:
    targets = [c for c in clause.named_children if c.type != "block"]
    if not targets:
        return True, set()
    names = {
        name
        for t in targets
        for n in subtree_nodes(t)
        if n.type == "identifier" and (name := parsed.text_of(n)) is not None
    }
    return False, names


def _block_has_raise(clause: Node) -> bool:
    block = next((c for c in clause.named_children if c.type == "block"), None)
    return block is not None and any(n.type == "raise_statement" for n in owned_nodes(block, SCOPE_BREAK))


def _try_http_exc_finding(parsed: ParsedFile, stmt: Node, check_id: str) -> Finding | None:
    if stmt.type != "try_statement" or not _raises_http_exception(parsed, stmt.child_by_field_name("body")):
        return None
    reraised = False
    for clause in stmt.named_children:
        if clause.type != "except_clause":
            continue
        is_bare, names = _except_names(parsed, clause)
        if "HTTPException" in names and _block_has_raise(clause):
            reraised = True
        elif (is_bare or bool(names & BROAD_EXCEPTS)) and not reraised:
            return Finding(parsed.path, line_of(clause), check_id, Severity.ERROR, HTTP_EXC_MSG)
    return None


def http_exception_findings(parsed: ParsedFile, body: Node, check_id: str) -> Iterator[Finding]:
    if "HTTPException" not in parsed.text or "except" not in parsed.text:
        return
    yield from (
        finding
        for stmt in owned_nodes(body, SCOPE_BREAK)
        if (finding := _try_http_exc_finding(parsed, stmt, check_id)) is not None
    )


def legacy_param_findings(
    parsed: ParsedFile,
    params: list[tuple[str, set[str], Node | None]],
    bindings: dict[str, str],
    check_id: str,
) -> Iterator[Finding]:
    for _, _, default in params:
        if default is None or default.type != "call":
            continue
        q = qualified_callee(callee_of(default), bindings) or ""
        tail = q.rsplit(".", 1)[-1]
        if q.startswith("fastapi.") and tail in LEGACY_PARAM_FUNCS:
            yield Finding(parsed.path, line_of(default), check_id, Severity.WARNING, LEGACY_MSG.format(name=tail))


def _is_depends_helper(params: list[tuple[str, set[str], Node | None]], bindings: dict[str, str]) -> bool:
    for _, types, default in params:
        q = (
            (qualified_callee(callee_of(default), bindings) or "")
            if default is not None and default.type == "call"
            else ""
        )
        if "Depends" in types or (q.startswith("fastapi.") and q.rsplit(".", 1)[-1] == "Depends"):
            return True
    return False


def depends_helper_findings(
    parsed: ParsedFile, bindings: dict[str, str], route_ids: set[int], check_id: str
) -> Iterator[Finding]:
    if "Depends" not in parsed.text:
        return
    for fn in parsed.nodes_of("function_definition"):
        pnode = None if fn.start_byte in route_ids else fn.child_by_field_name("parameters")
        if pnode is None:
            continue
        params = [param_info(parsed, p) for p in pnode.named_children]
        if _is_depends_helper(params, bindings):
            yield from legacy_param_findings(parsed, params, bindings, check_id)


def is_unbounded_upload_read(parsed: ParsedFile, args: Node | None) -> bool:
    if args is None:
        return False
    items = [c for c in args.named_children if c.type != "comment"]
    if not items:
        return True
    val = items[0].child_by_field_name("value") if items[0].type == "keyword_argument" else items[0]
    return len(items) == 1 and (parsed.text_of(val) or "").strip("() ") == "-1"


def _is_upload_guard_node(parsed: ParsedFile, node: Node) -> bool:
    if node.type == "identifier":
        name = parsed.text_of(node) or ""
        return name.startswith("MAX_") or any(k in name.lower() for k in UPLOAD_GUARDS)
    if node.type == "string":
        text = (parsed.text_of(node) or "").lower()
        return any(k in text for k in UPLOAD_GUARDS)
    return False


def _dec_has_204_status(parsed: ParsedFile, dec: Node) -> bool:
    args = dec.child_by_field_name("arguments")
    if args is None:
        return False
    for child in args.named_children:
        if child.type != "keyword_argument" or parsed.text_of(child.child_by_field_name("name")) != "status_code":
            continue
        val = (parsed.text_of(child.child_by_field_name("value")) or "").strip()
        if val == "204" or val.endswith(("HTTP_204_NO_CONTENT", ".NO_CONTENT")):
            return True
    return False


def _is_204_route(parsed: ParsedFile, route_decs: list[Node]) -> bool:
    return any(_dec_has_204_status(parsed, dec) for dec in route_decs)


def _returns_non_none_body(ret: Node) -> bool:
    if not ret.named_child_count:
        return False
    val = ret.named_child(0)
    if val.type == "none":
        return False
    return not (val.type == "call" and callee_of(val).rsplit(".", 1)[-1].endswith("Response"))


def no_content_return_findings(
    parsed: ParsedFile, body: Node, route_decs: list[Node], check_id: str
) -> Iterator[Finding]:
    if not _is_204_route(parsed, route_decs):
        return
    for node in owned_nodes(body, SCOPE_BREAK):
        if node.type == "return_statement" and _returns_non_none_body(node):
            yield Finding(parsed.path, line_of(node), check_id, Severity.ERROR, NO_CONTENT_MSG)


def has_upload_guard(parsed: ParsedFile, body: Node) -> bool:
    return any(_is_upload_guard_node(parsed, node) for node in owned_nodes(body, SCOPE_BREAK))
