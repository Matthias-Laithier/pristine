import re
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.security_hygiene.patterns import error_finding
from pristine.reports.findings import Finding
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, node_text, subtree_nodes
from pristine.syntax.python_calls import keyword_values, positional_arguments, qualified_callee
from pristine.syntax.python_scopes import ancestors

HTTP_RESPONSE_TYPES = frozenset(
    {"JSONResponse", "Response", "PlainTextResponse", "HTMLResponse", "jsonify", "make_response"}
)
BROAD_EXCEPTIONS = frozenset({"Exception", "BaseException"})
HTTP_5XX_MIN = 500
HTTP_5XX_MAX = 599
HTTP_5XX_CONST_RE = re.compile(r"^HTTP_5\d\d(?:_|$)")
MIN_TWO_ARGS = 2
ERROR_EXPOSURE_FIX = "return a generic error message and log full exception details server-side"


def _except_clause_aliases(clause: Node) -> Iterator[str]:
    for child in clause.named_children:
        if child.type == "as_pattern" and (alias := node_text(child.child_by_field_name("alias"))) is not None:
            yield alias


def _is_broad_except_clause(clause: Node) -> bool:
    value = clause.child_by_field_name("value")
    if value is None:
        return True
    if value.type == "as_pattern":
        if not value.named_child_count:
            return True
        target = value.named_child(0)
    else:
        target = value
    items = target.named_children if target.type == "tuple" else (target,)
    return any((node_text(item) or "").rsplit(".", 1)[-1] in BROAD_EXCEPTIONS for item in items)


def _enclosing_except_context(node: Node) -> tuple[set[str], bool]:
    names: set[str] = set()
    in_broad = False
    for parent in ancestors(node):
        if parent.type in {"function_definition", "lambda"}:
            break
        if parent.type == "except_clause":
            names.update(_except_clause_aliases(parent))
            in_broad = in_broad or _is_broad_except_clause(parent)
    return names, in_broad


def _has_format_exc(node: Node, bindings: dict[str, str]) -> bool:
    for sub in subtree_nodes(node):
        if sub.type != "call":
            continue
        callee = callee_of(sub)
        if callee == "traceback.format_exc" or qualified_callee(callee, bindings) == "traceback.format_exc":
            return True
    return False


def _is_bare_exc_identifier(sub: Node, exc_vars: set[str]) -> bool:
    if sub.type != "identifier" or (node_text(sub) or "") not in exc_vars:
        return False
    parent = sub.parent
    return not (parent is not None and parent.type == "attribute" and parent.child_by_field_name("attribute") == sub)


def _embeds_exception_var(node: Node, exc_vars: set[str]) -> bool:
    return bool(exc_vars) and any(_is_bare_exc_identifier(sub, exc_vars) for sub in subtree_nodes(node))


def _is_repr_of_exc(node: Node, exc_vars: set[str]) -> bool:
    if node.type != "call" or callee_of(node) != "repr":
        return False
    args = node.child_by_field_name("arguments")
    return args is not None and _embeds_exception_var(args, exc_vars)


def _has_repr_of_exc(node: Node, exc_vars: set[str]) -> bool:
    return bool(exc_vars) and any(_is_repr_of_exc(sub, exc_vars) for sub in subtree_nodes(node))


def _is_5xx_status(node: Node | None) -> bool:
    if node is None:
        return False
    if node.type == "integer":
        raw = (node_text(node) or "").replace("_", "")
        return raw.isdigit() and HTTP_5XX_MIN <= int(raw) <= HTTP_5XX_MAX
    if node.type in {"identifier", "attribute"}:
        tail = (node_text(node) or "").rsplit(".", 1)[-1]
        return bool(HTTP_5XX_CONST_RE.match(tail))
    return False


def _http_exception_args(call: Node) -> tuple[Node | None, Node | None]:
    args_node = call.child_by_field_name("arguments")
    if args_node is None:
        return None, None
    args = args_node.named_children
    keywords = keyword_values(args)
    positional = positional_arguments(args)
    status = keywords.get("status_code") or (positional[0] if positional else None)
    detail = keywords.get("detail") or (positional[1] if len(positional) >= MIN_TWO_ARGS else None)
    return status, detail


def _response_status(call: Node) -> Node | None:
    args_node = call.child_by_field_name("arguments")
    if args_node is None:
        return None
    kw = keyword_values(args_node.named_children)
    return kw.get("status_code") or kw.get("status")


def _http_exception_exposure(parsed: ParsedFile, call: Node, bindings: dict[str, str]) -> Finding | None:
    status_node, detail = _http_exception_args(call)
    if detail is None:
        return None
    exc_vars, in_broad = _enclosing_except_context(call)
    exposed = (
        _has_format_exc(detail, bindings)
        or _has_repr_of_exc(detail, exc_vars)
        or ((_is_5xx_status(status_node) or in_broad) and _embeds_exception_var(detail, exc_vars))
    )
    if not exposed:
        return None
    return error_finding(parsed.path, call, f"exposes raw exception details in HTTPException; {ERROR_EXPOSURE_FIX}")


def _http_call_exposure(parsed: ParsedFile, call: Node, bindings: dict[str, str]) -> Finding | None:
    tail = callee_of(call).rsplit(".", 1)[-1]
    if tail == "HTTPException":
        return _http_exception_exposure(parsed, call, bindings)
    if tail not in HTTP_RESPONSE_TYPES:
        return None
    if _has_format_exc(call, bindings):
        return error_finding(parsed.path, call, f"exposes raw traceback in '{tail}'; {ERROR_EXPOSURE_FIX}")
    exc_vars, in_broad = _enclosing_except_context(call)
    if _has_repr_of_exc(call, exc_vars) or (
        (_is_5xx_status(_response_status(call)) or in_broad) and _embeds_exception_var(call, exc_vars)
    ):
        return error_finding(parsed.path, call, f"exposes raw exception details in '{tail}'; {ERROR_EXPOSURE_FIX}")
    return None


def scan_python_http_errors(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    reported: set[int] = set()
    for call in parsed.nodes_of("call"):
        if (finding := _http_call_exposure(parsed, call, bindings)) is not None and finding.line not in reported:
            reported.add(finding.line)
            yield finding
