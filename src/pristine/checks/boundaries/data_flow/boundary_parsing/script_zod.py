from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.clients.script_calls import script_bindings
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, compact_text, line_of, node_text

SCRIPT_BOUNDARY_TOKENS = (
    "JSON",
    "json",
    "text",
    "formData",
    "Storage",
    "searchParams",
    "URLSearchParams",
    "fromEntries",
    "useLoaderData",
    "useRouteLoaderData",
    "history",
)
ZOD_PARSE_METHODS = frozenset({"parse", "parseAsync"})
ZOD_ANY_FIX = "replace 'z.any()' with an explicit Zod schema or 'z.unknown()' and narrow it"
ZOD_DISCARD_MESSAGE = (
    "discards Zod '.parse()' return value (which strips unknown keys and applies defaults/transforms); "
    "assign and use the parsed result"
)


def unwrap_script_expr(node: Node | None) -> Node | None:
    while node is not None:
        kind = node.type
        if kind in {"parenthesized_expression", "await_expression", "as_expression"}:
            node = node.named_child(0) if node.named_child_count else None
        elif kind == "type_assertion":
            count = node.named_child_count
            node = node.named_child(count - 1) if count else None
        else:
            return node
    return None


def zod_aliases(parsed: ParsedFile) -> set[str]:
    aliases = {"z"}
    if "zod" not in parsed.text:
        return aliases
    for local, target in script_bindings(parsed).items():
        if target == "zod" or (target.startswith("zod/") and target.endswith(("/z", "/default"))):
            aliases.add(local)
    return aliases


def _chain_step(node: Node) -> Node | None:
    if node.type == "call_expression":
        return unwrap_script_expr(node.child_by_field_name("function"))
    if node.type == "member_expression":
        return unwrap_script_expr(node.child_by_field_name("object"))
    return None


def is_zod_chain(node: Node | None, zod_vars: set[str], aliases: set[str]) -> bool:
    current = unwrap_script_expr(node)
    if current is None or current.type != "call_expression":
        return False
    while (nxt := _chain_step(current)) is not None:
        name = node_text(nxt) or "" if nxt.type == "identifier" else ""
        if current.type == "member_expression" and (name in aliases or name in zod_vars or name.endswith("Schema")):
            return True
        current = nxt
    return False


def _is_zod_schema(node: Node | None, zod_vars: set[str], aliases: set[str]) -> bool:
    expr = unwrap_script_expr(node)
    if expr is None:
        return False
    if expr.type == "identifier":
        name = node_text(expr) or ""
        return name in zod_vars or name.endswith("Schema")
    return is_zod_chain(expr, zod_vars, aliases)


def discarded_parse_callee(node: Node) -> Node | None:
    if not node.named_child_count:
        return None
    call = unwrap_script_expr(node.named_child(0))
    callee_node = call.child_by_field_name("function") if call is not None and call.type == "call_expression" else None
    if callee_node is None or callee_node.type != "member_expression":
        return None
    return callee_node if node_text(callee_node.child_by_field_name("property")) in ZOD_PARSE_METHODS else None


def discarded_zod_parse_finding(
    parsed: ParsedFile, node: Node, callee: Node, zod_vars: set[str], aliases: set[str], check_id: str
) -> Finding | None:
    if _is_zod_schema(callee.child_by_field_name("object"), zod_vars, aliases):
        return Finding(parsed.path, line_of(node), check_id, Severity.ERROR, ZOD_DISCARD_MESSAGE)
    return None


def zod_any_findings(parsed: ParsedFile, aliases: set[str], check_id: str) -> Iterator[Finding]:
    message = f"bypasses Zod validation with 'z.any()'; {ZOD_ANY_FIX}"
    for call in parsed.nodes_of("call_expression"):
        fn = call.child_by_field_name("function")
        if (
            fn is not None
            and fn.type == "member_expression"
            and parsed.text_of(fn.child_by_field_name("property")) == "any"
            and compact_text(fn.child_by_field_name("object")) in aliases
        ):
            yield Finding(parsed.path, line_of(call), check_id, Severity.ERROR, message)
