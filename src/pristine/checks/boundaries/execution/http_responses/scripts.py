from collections import defaultdict
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.clients.script_calls import enclosing_function
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, line_of, node_text, owned_nodes

CHECK_ID = "SAFE-17"
BODY_METHODS = frozenset({"json", "text", "arrayBuffer", "blob"})
STATUS_PROPS = frozenset({"ok", "status"})
BODY_AND_STATUS = BODY_METHODS | STATUS_PROPS
FETCH_CALLEES = frozenset({"fetch", "globalThis.fetch", "window.fetch"})
FETCH_FIX = "check 'response.ok' or 'response.status' before reading the response body"


def _unwrap(node: Node | None) -> Node | None:
    while node is not None and node.type in {"parenthesized_expression", "await_expression"}:
        node = node.named_children[0] if node.named_children else None
    return node


def _is_fetch_call(node: Node | None) -> bool:
    call = _unwrap(node)
    return call is not None and call.type == "call_expression" and callee_of(call) in FETCH_CALLEES


def _first_param_name(callback: Node) -> str | None:
    param = callback.child_by_field_name("parameter")
    if param is not None and param.type == "identifier":
        return node_text(param)
    params = callback.child_by_field_name("parameters")
    first = params.named_children[0] if params is not None and params.named_children else None
    if first is None:
        return None
    if first.type == "identifier":
        return node_text(first)
    pattern = first.child_by_field_name("pattern")
    return node_text(pattern) if pattern is not None and pattern.type == "identifier" else None


def _then_fetch_finding(parsed: ParsedFile, call: Node) -> Finding | None:
    args = call.child_by_field_name("arguments")
    callback = args.named_children[0] if args is not None and args.named_children else None
    if callback is None or callback.type not in FUNCTION_KINDS or (param := _first_param_name(callback)) is None:
        return None
    first_read: tuple[int, str] | None = None
    for node in owned_nodes(callback, FUNCTION_KINDS):
        if node.type != "member_expression":
            continue
        prop = parsed.text_of(node.child_by_field_name("property")) or ""
        obj = node.child_by_field_name("object")
        if prop not in BODY_AND_STATUS or obj is None or obj.type != "identifier" or parsed.text_of(obj) != param:
            continue
        if prop in STATUS_PROPS:
            return None
        if first_read is None and node.parent is not None and node.parent.type == "call_expression":
            first_read = (line_of(node), prop)
    if first_read is None:
        return None
    line, method = first_read
    return Finding(
        parsed.path,
        line,
        CHECK_ID,
        Severity.ERROR,
        f"reads '{param}.{method}()' without checking '{param}.ok' or '{param}.status'; {FETCH_FIX}",
    )


def _inline_fetch_reads(parsed: ParsedFile) -> Iterator[Finding]:
    for call in parsed.nodes_of("call_expression"):
        fn = call.child_by_field_name("function")
        if fn is None or fn.type != "member_expression":
            continue
        member = parsed.text_of(fn.child_by_field_name("property")) or ""
        if (member not in BODY_METHODS and member != "then") or not _is_fetch_call(fn.child_by_field_name("object")):
            continue
        if member in BODY_METHODS:
            yield Finding(
                parsed.path,
                line_of(call),
                CHECK_ID,
                Severity.ERROR,
                f"reads fetch response '.{member}()' without checking 'response.ok'; {FETCH_FIX}",
            )
        elif (finding := _then_fetch_finding(parsed, call)) is not None:
            yield finding


def _var_fetch_findings(parsed: ParsedFile, candidates_by_scope: dict[Node, set[str]]) -> Iterator[Finding]:
    root = parsed.root
    checked: dict[Node, set[str]] = defaultdict(set)
    reads: dict[Node, dict[str, tuple[int, str]]] = defaultdict(dict)
    for node in parsed.nodes_of("member_expression"):
        prop = parsed.text_of(node.child_by_field_name("property")) or ""
        obj = node.child_by_field_name("object")
        if prop not in BODY_AND_STATUS or obj is None or obj.type != "identifier":
            continue
        scope = enclosing_function(node) or root
        if (name := parsed.text_of(obj) or "") not in candidates_by_scope.get(scope, ()):
            continue
        if prop in STATUS_PROPS:
            checked[scope].add(name)
        elif node.parent is not None and node.parent.type == "call_expression":
            reads[scope].setdefault(name, (line_of(node), prop))
    yield from (
        Finding(
            parsed.path,
            line,
            CHECK_ID,
            Severity.ERROR,
            f"reads '{name}.{method}()' without checking '{name}.ok' or '{name}.status'; {FETCH_FIX}",
        )
        for scope, scope_reads in reads.items()
        for name, (line, method) in sorted(scope_reads.items())
        if name not in checked.get(scope, ())
    )


def script_http_responses(parsed: ParsedFile) -> Iterator[Finding]:
    findings = list(_inline_fetch_reads(parsed))
    root = parsed.root
    candidates_by_scope: dict[Node, set[str]] = defaultdict(set)
    for node in parsed.nodes_of("variable_declarator"):
        target = node.child_by_field_name("name")
        if (
            target is not None
            and target.type == "identifier"
            and _is_fetch_call(node.child_by_field_name("value"))
            and (name := parsed.text_of(target)) is not None
        ):
            candidates_by_scope[enclosing_function(node) or root].add(name)
    if candidates_by_scope:
        findings.extend(_var_fetch_findings(parsed, candidates_by_scope))
    yield from sorted(findings, key=lambda finding: finding.line)
