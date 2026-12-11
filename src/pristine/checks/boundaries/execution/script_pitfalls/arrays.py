from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, line_of, owned_nodes, returns_jsx, script_function_name

CHECK_ID = "SAFE-39"
CALLBACK_KINDS = frozenset({"arrow_function", "function_expression"})
SCRIPT_FUNC_KINDS = FUNCTION_KINDS | {"generator_function"}
MUTATING_ARRAY_METHODS = frozenset({"sort", "reverse"})
COPY_SUFFIXES = (".slice", ".concat", ".filter", ".map", ".flat", ".flatMap")
COPY_CALLS = frozenset({"Array.from", "Object.keys", "Object.values", "Object.entries", "structuredClone"})
JSX_LANGUAGES = frozenset({"jsx", "tsx"})
HOOK_PREFIX = "use"
HOOK_PREFIX_LEN = len(HOOK_PREFIX)
SORT_NO_CMP_MSG = "sort() sorts lexicographically and mutates in place; pass a comparator and prefer toSorted()"
REDUCE_SPREAD_MSG = (
    "spreading the accumulator in reduce() causes O(n^2) copying; "
    "mutate a fresh local accumulator or use Object.fromEntries/map"
)


def _unwrap_parens(node: Node) -> Node:
    while node.type == "parenthesized_expression" and node.named_child_count:
        if (inner := node.named_child(0)) is None:
            break
        node = inner
    return node


def _is_react_name(parsed: ParsedFile, fn: Node, name: str) -> bool:
    if name.startswith(HOOK_PREFIX) and len(name) > HOOK_PREFIX_LEN and name[HOOK_PREFIX_LEN].isupper():
        return True
    return name[0].isupper() and (parsed.language in JSX_LANGUAGES or returns_jsx(fn))


def _enclosing_react_name(parsed: ParsedFile, node: Node) -> str | None:
    parent = node.parent
    while parent is not None:
        if (
            parent.type in SCRIPT_FUNC_KINDS
            and (name := script_function_name(parent)) is not None
            and _is_react_name(parsed, parent, name)
        ):
            return name
        parent = parent.parent
    return None


def _is_fresh_copy(obj: Node) -> bool:
    target = _unwrap_parens(obj)
    if target.type == "array":
        return True
    if target.type != "call_expression":
        return False
    callee = callee_of(target)
    return callee in COPY_CALLS or callee.endswith(COPY_SUFFIXES)


def _is_object_keys_call(obj: Node) -> bool:
    target = _unwrap_parens(obj)
    return target.type == "call_expression" and callee_of(target) == "Object.keys"


def _sort_and_reverse_findings(parsed: ParsedFile) -> Iterator[Finding]:
    if "sort" not in parsed.text and "reverse" not in parsed.text:
        return
    for call in parsed.nodes_of("call_expression"):
        fn = call.child_by_field_name("function")
        if fn is None or fn.type != "member_expression":
            continue
        method = parsed.text_of(fn.child_by_field_name("property"))
        if method not in MUTATING_ARRAY_METHODS:
            continue
        args = call.child_by_field_name("arguments")
        obj = fn.child_by_field_name("object")
        if (
            method == "sort"
            and (args is None or args.named_child_count == 0)
            and (obj is None or not _is_object_keys_call(obj))
        ):
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, SORT_NO_CMP_MSG)
            continue
        if obj is None or _is_fresh_copy(obj):
            continue
        if (react_fn := _enclosing_react_name(parsed, call)) is not None:
            msg = (
                f"mutating '{method}()' inside React component/hook '{react_fn}' mutates props or state in place; "
                "copy first or use toSorted()/toReversed()"
            )
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, msg)


def _first_param_name(parsed: ParsedFile, callback: Node) -> str | None:
    params = callback.child_by_field_name("parameters")
    if params is None:
        param = callback.child_by_field_name("parameter")
        return parsed.text_of(param) if param is not None and param.type == "identifier" else None
    if not params.named_child_count:
        return None
    first = params.named_child(0)
    if first is None:
        return None
    if first.type == "identifier":
        return parsed.text_of(first)
    pattern = first.child_by_field_name("pattern")
    return parsed.text_of(pattern) if pattern is not None and pattern.type == "identifier" else None


def _spreads_acc(parsed: ParsedFile, expr: Node, acc: str) -> bool:
    target = _unwrap_parens(expr)
    if target.type not in {"object", "array"}:
        return False
    for child in target.named_children:
        if child.type != "spread_element" or not child.named_child_count:
            continue
        inner = child.named_child(0)
        if inner is not None and inner.type == "identifier" and parsed.text_of(inner) == acc:
            return True
    return False


def _callback_spreads_acc(parsed: ParsedFile, callback: Node, acc: str) -> bool:
    body = callback.child_by_field_name("body")
    if body is None:
        return False
    if body.type != "statement_block":
        return _spreads_acc(parsed, body, acc)
    for node in owned_nodes(body, SCRIPT_FUNC_KINDS):
        if node.type != "return_statement" or not node.named_child_count:
            continue
        if (value := node.named_child(0)) is not None and _spreads_acc(parsed, value, acc):
            return True
    return False


def _reduce_findings(parsed: ParsedFile) -> Iterator[Finding]:
    if "reduce" not in parsed.text or "..." not in parsed.text:
        return
    for call in parsed.nodes_of("call_expression"):
        fn = call.child_by_field_name("function")
        if fn is None or fn.type != "member_expression":
            continue
        if parsed.text_of(fn.child_by_field_name("property")) != "reduce":
            continue
        args = call.child_by_field_name("arguments")
        if args is None or not args.named_child_count:
            continue
        first = args.named_child(0)
        if first is None:
            continue
        callback = _unwrap_parens(first)
        if callback.type not in CALLBACK_KINDS:
            continue
        if (acc := _first_param_name(parsed, callback)) is not None and _callback_spreads_acc(parsed, callback, acc):
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, REDUCE_SPREAD_MSG)


def array_findings(parsed: ParsedFile) -> list[Finding]:
    return [*_sort_and_reverse_findings(parsed), *_reduce_findings(parsed)]
