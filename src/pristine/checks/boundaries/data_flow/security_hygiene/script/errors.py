from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.security_hygiene.patterns import error_finding, is_secret_env_key
from pristine.clients.literals import string_content
from pristine.reports.findings import Finding
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, compact_text, line_of, node_text, subtree_nodes
from pristine.syntax.python_scopes import ancestors

FALLBACK_OPS = frozenset({"||", "??"})
HTTP_5XX_MIN = 500
HTTP_5XX_MAX = 599
MIN_TWO_ARGS = 2
EXPRESS_SEND_METHODS = frozenset({"json", "send"})
EXPRESS_STATUS_METHODS = frozenset({"status", "code"})
EXPRESS_RECEIVERS = frozenset({"res", "response", "reply"})
HONO_RECEIVERS = frozenset({"c", "ctx"})
HONO_METHODS = frozenset({"json", "text"})
WEB_RESPONSE_CALLEES = frozenset({"NextResponse.json", "Response.json"})
FALLBACK_FIX = "require the secret from the environment or secret manager without a hardcoded fallback"
ERROR_EXPOSURE_FIX = "return a generic error message and log full exception details server-side"


def _non_empty_script_string(node: Node | None) -> str | None:
    if node is None:
        return None
    if node.type == "string":
        content = string_content(node)
        return content if content is not None and bool(content) else None
    if node.type == "template_string" and not any(c.type == "template_substitution" for c in node.named_children):
        content = (node_text(node) or "").strip("`")
        return content if content else None
    return None


def _process_env_key(node: Node | None) -> str | None:
    if node is None or compact_text(node.child_by_field_name("object")) != "process.env":
        return None
    if node.type == "member_expression":
        return node_text(node.child_by_field_name("property"))
    if node.type == "subscript_expression":
        return string_content(node.child_by_field_name("index"))
    return None


def _script_env_fallback_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for expr in parsed.nodes_of("binary_expression"):
        if node_text(expr.child_by_field_name("operator")) not in FALLBACK_OPS:
            continue
        key = _process_env_key(expr.child_by_field_name("left"))
        if (
            key is not None
            and is_secret_env_key(key)
            and _non_empty_script_string(expr.child_by_field_name("right")) is not None
        ):
            yield error_finding(parsed.path, expr, f"hardcoded fallback default for secret '{key}'; {FALLBACK_FIX}")


def _int_literal(node: Node | None) -> int | None:
    if node is None or node.type != "number":
        return None
    raw = node_text(node) or ""
    return int(raw) if raw.isdigit() else None


def _status_from_options_obj(node: Node | None) -> int | None:
    if node is None or node.type != "object":
        return None
    for pair in node.named_children:
        if pair.type == "pair" and node_text(pair.child_by_field_name("key")) == "status":
            return _int_literal(pair.child_by_field_name("value"))
    return None


def _express_response_status(call: Node) -> tuple[bool, int | None]:
    fn = call.child_by_field_name("function")
    if (
        fn is None
        or fn.type != "member_expression"
        or (node_text(fn.child_by_field_name("property")) or "") not in EXPRESS_SEND_METHODS
        or (obj := fn.child_by_field_name("object")) is None
    ):
        return False, None
    if obj.type == "identifier" and (node_text(obj) or "") in EXPRESS_RECEIVERS:
        return True, None
    inner_fn = obj.child_by_field_name("function") if obj.type == "call_expression" else None
    if inner_fn is None or inner_fn.type != "member_expression":
        return False, None
    inner_method = node_text(inner_fn.child_by_field_name("property")) or ""
    inner_obj = compact_text(inner_fn.child_by_field_name("object")).rsplit(".", 1)[-1]
    if inner_method not in EXPRESS_STATUS_METHODS or inner_obj not in EXPRESS_RECEIVERS:
        return False, None
    inner_args = obj.child_by_field_name("arguments")
    return True, _int_literal(
        inner_args.named_child(0)
    ) if inner_args is not None and inner_args.named_child_count else None


def _http_response_info(node: Node) -> tuple[bool, int | None]:
    args_node = node.child_by_field_name("arguments")
    args = [] if args_node is None else args_node.named_children
    if node.type == "new_expression":
        ctor = compact_text(node.child_by_field_name("constructor"))
        if ctor in {"Response", "NextResponse"}:
            return True, _status_from_options_obj(args[1] if len(args) >= MIN_TWO_ARGS else None)
        return False, None
    callee = callee_of(node)
    if callee in WEB_RESPONSE_CALLEES:
        return True, _status_from_options_obj(args[1] if len(args) >= MIN_TWO_ARGS else None)
    receiver, dot, method = callee.rpartition(".")
    if dot and receiver in HONO_RECEIVERS and method in HONO_METHODS:
        return True, _int_literal(args[1] if len(args) >= MIN_TWO_ARGS else None)
    return _express_response_status(node)


def _enclosing_catch_vars(node: Node) -> set[str]:
    names: set[str] = set()
    for parent in ancestors(node):
        if parent.type in FUNCTION_KINDS:
            break
        param = parent.child_by_field_name("parameter") if parent.type == "catch_clause" else None
        if param is not None and param.type == "identifier" and (name := node_text(param)) is not None:
            names.add(name)
    return names


def _is_string_of_catch(sub: Node, catch_vars: set[str]) -> bool:
    if sub.type != "call_expression" or callee_of(sub) != "String":
        return False
    call_args = sub.child_by_field_name("arguments")
    first = call_args.named_child(0) if call_args is not None and call_args.named_child_count else None
    return first is not None and first.type == "identifier" and (node_text(first) or "") in catch_vars


def _is_template_of_catch(sub: Node, catch_vars: set[str]) -> bool:
    return sub.type == "template_substitution" and any(
        n.type == "identifier" and (node_text(n) or "") in catch_vars for n in subtree_nodes(sub)
    )


def _member_error_kind(sub: Node, catch_vars: set[str], *, is_5xx: bool) -> str | None:
    if sub.type != "member_expression":
        return None
    obj = node_text(sub.child_by_field_name("object")) or ""
    if obj not in catch_vars:
        return None
    prop = node_text(sub.child_by_field_name("property")) or ""
    if prop == "stack":
        return "stack trace"
    return "raw error message" if is_5xx and prop == "message" else None


def _exposed_error_kind(args: Node, catch_vars: set[str], *, is_5xx: bool) -> str | None:
    found_message = False
    for sub in subtree_nodes(args):
        kind = _member_error_kind(sub, catch_vars, is_5xx=is_5xx)
        if kind == "stack trace":
            return kind
        if kind is not None or (
            is_5xx and (_is_string_of_catch(sub, catch_vars) or _is_template_of_catch(sub, catch_vars))
        ):
            found_message = True
    return "raw error message" if found_message else None


def _script_http_error_findings(parsed: ParsedFile) -> Iterator[Finding]:
    reported: set[int] = set()
    for node in parsed.nodes_of("call_expression", "new_expression"):
        is_resp, status = _http_response_info(node)
        if not is_resp or (args := node.child_by_field_name("arguments")) is None:
            continue
        if not (catch_vars := _enclosing_catch_vars(node)):
            continue
        is_5xx = status is not None and HTTP_5XX_MIN <= status <= HTTP_5XX_MAX
        if (kind := _exposed_error_kind(args, catch_vars, is_5xx=is_5xx)) is not None and line_of(node) not in reported:
            reported.add(line_of(node))
            yield error_finding(parsed.path, node, f"exposes {kind} in HTTP response; {ERROR_EXPOSURE_FIX}")


def scan_script_defaults_and_errors(parsed: ParsedFile) -> Iterator[Finding]:
    text = parsed.text
    if "process.env" in text and ("||" in text or "??" in text):
        yield from _script_env_fallback_findings(parsed)
    if "catch" in text:
        yield from _script_http_error_findings(parsed)
