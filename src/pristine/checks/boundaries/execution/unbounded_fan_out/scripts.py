lazy from tree_sitter import Node

from pristine.clients.script_calls import (
    ScriptScopes,
    enclosing_function,
    qualified_script_call,
    script_bindings,
    script_scopes,
)
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of, node_text
from pristine.syntax.python_scopes import own_nodes

SIZE_KEYS = frozenset({"limit", "size", "pageSize", "take", "maxResults", "count"})


def imported_load(value: Node | None, bindings: dict[str, str], scopes: ScriptScopes) -> bool:
    if value is None or value.type != "await_expression" or not value.named_children:
        return False
    call = value.named_children[0]
    if call.type != "call_expression" or qualified_script_call(call, bindings, scopes) is None:
        return False
    keys = {node_text(node.child_by_field_name("key")) for node in all_nodes(call) if node.type == "pair"}
    args = call.child_by_field_name("arguments")
    return not (args is not None and any(a.type == "number" for a in args.named_children)) and not (keys & SIZE_KEYS)


def loaded_collection(mapped: Node, name: str, bindings: dict[str, str], scopes: ScriptScopes) -> bool:
    scope = enclosing_function(mapped)
    if scope is None:
        return False
    params = scope.child_by_field_name("parameters")
    if params is not None and any(node_text(node) == name for node in all_nodes(params)):
        return False
    body = scope.child_by_field_name("body") or scope
    assignments = [
        node
        for node in (body, *own_nodes(body, FUNCTION_KINDS))
        if node.type in {"variable_declarator", "assignment_expression"}
        and node_text(node.child_by_field_name("name") or node.child_by_field_name("left")) == name
    ]
    return (
        bool(assignments)
        and any(node.start_byte < mapped.start_byte for node in assignments)
        and all(
            imported_load(n.child_by_field_name("value") or n.child_by_field_name("right"), bindings, scopes)
            for n in assignments
        )
    )


def fanned_map(arguments: list[Node]) -> tuple[Node, str] | None:
    if len(arguments) != 1 or arguments[0].type != "call_expression":
        return None
    mapped = arguments[0]
    member = mapped.child_by_field_name("function")
    receiver = None if member is None else member.child_by_field_name("object")
    if (
        member is None
        or receiver is None
        or receiver.type != "identifier"
        or node_text(member.child_by_field_name("property")) != "map"
    ):
        return None
    callbacks = mapped.child_by_field_name("arguments")
    cb = callbacks.named_children[0] if callbacks and callbacks.named_children else None
    if cb is None or cb.type not in FUNCTION_KINDS or not any(c.type == "async" for c in cb.children):
        return None
    body = cb.child_by_field_name("body")
    if body is None or not any(n.type == "await_expression" for n in (body, *own_nodes(body, FUNCTION_KINDS))):
        return None
    return mapped, node_text(receiver) or ""


def callback_uses_limiter(parsed: ParsedFile, mapped: Node, bindings: dict[str, str], scopes: ScriptScopes) -> bool:
    factories = {name for name, target in bindings.items() if target == "p-limit/default"}
    if not factories:
        return False
    limiters = {
        parsed.text_of(node.child_by_field_name("name")) or ""
        for node in parsed.nodes_of("variable_declarator")
        if (val := node.child_by_field_name("value")) is not None
        and val.type == "call_expression"
        and callee_of(val) in factories
        and not scopes.is_shadowed(val, callee_of(val), include_imports=False)
    }
    args = mapped.child_by_field_name("arguments")
    cb = args.named_children[0] if args and args.named_children else None
    return cb is not None and any(callee_of(c) in limiters for c in all_nodes(cb) if c.type == "call_expression")


def script_fan_out(parsed: ParsedFile) -> list[Finding]:
    if parsed.is_test:
        return []
    bindings = script_bindings(parsed)
    if not bindings or any(
        target.startswith(("@temporalio/", "@mistralai/workflows/")) for target in bindings.values()
    ):
        return []
    scopes = script_scopes(parsed)
    return [
        Finding(
            parsed.path,
            line_of(call),
            "SAFE-8",
            Severity.WARNING,
            f"'{callee_of(call)}' fans out over '{mapped[1]}' with no concurrency bound; use a bounded concurrency limiter",
        )
        for call in parsed.nodes_of("call_expression")
        if callee_of(call) == "Promise.all"
        and (args := call.child_by_field_name("arguments")) is not None
        and (mapped := fanned_map(args.named_children)) is not None
        and not scopes.is_shadowed(call, "Promise")
        and loaded_collection(mapped[0], mapped[1], bindings, scopes)
        and not callback_uses_limiter(parsed, mapped[0], bindings, scopes)
    ]
