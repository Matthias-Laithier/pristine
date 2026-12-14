from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, line_of, top_level_statements

CHECK_ID = "SAFE-39"
CALLBACK_KINDS = frozenset({"arrow_function", "function_expression"})
SCRIPT_FUNC_KINDS = FUNCTION_KINDS | {"generator_function"}
DECL_KINDS = frozenset({"lexical_declaration", "variable_declaration"})
REGEX_METHODS = frozenset({"test", "exec"})
STATEFUL_FLAGS = frozenset({"g", "y"})
REGEXP_FLAGS_ARG_COUNT = 2
FOREACH_MSG = "forEach ignores returned promises; use for..of or bounded concurrency"
PROMISE_MSG = "async Promise executor swallows rejections; use an async function directly"
SILENT_CATCH_MSG = "silent .catch() swallows async rejections; log, handle, or propagate the error"


def _unwrap_parens(node: Node) -> Node:
    while node.type == "parenthesized_expression" and node.named_child_count:
        node = node.named_child(0)
    return node


def _is_async_callback(node: Node | None) -> bool:
    if node is None:
        return False
    target = _unwrap_parens(node)
    return target.type in CALLBACK_KINDS and any(child.type == "async" for child in target.children)


def _first_arg(node: Node) -> Node | None:
    args = node.child_by_field_name("arguments")
    return args.named_child(0) if args is not None and args.named_child_count else None


def _is_stateful_regex(parsed: ParsedFile, value: Node) -> bool:
    target = _unwrap_parens(value)
    if target.type == "regex":
        flags = parsed.text_of(target.child_by_field_name("flags")) or ""
        return any(flag in flags for flag in STATEFUL_FLAGS)
    if target.type != "new_expression":
        return False
    if parsed.text_of(target.child_by_field_name("constructor")) != "RegExp":
        return False
    args = target.child_by_field_name("arguments")
    if args is None or args.named_child_count < REGEXP_FLAGS_ARG_COUNT:
        return False
    flags_arg = args.named_child(1)
    if flags_arg.type != "string":
        return False
    flags = parsed.text_of(flags_arg) or ""
    return any(flag in flags for flag in STATEFUL_FLAGS)


def _stateful_decl_name(parsed: ParsedFile, decl: Node) -> str | None:
    if decl.type != "variable_declarator":
        return None
    name_node, value = decl.child_by_field_name("name"), decl.child_by_field_name("value")
    if name_node is None or name_node.type != "identifier" or value is None or not _is_stateful_regex(parsed, value):
        return None
    return parsed.text_of(name_node)


def _module_stateful_regexes(parsed: ParsedFile) -> frozenset[str]:
    names = {
        name
        for stmt in top_level_statements(parsed)
        if stmt.type in DECL_KINDS
        for decl in stmt.named_children
        if (name := _stateful_decl_name(parsed, decl)) is not None
    }
    return frozenset(names)


def _inside_function(node: Node) -> bool:
    parent = node.parent
    while parent is not None:
        if parent.type in SCRIPT_FUNC_KINDS:
            return True
        parent = parent.parent
    return False


def _foreach_findings(parsed: ParsedFile) -> Iterator[Finding]:
    if "forEach" not in parsed.text or "async" not in parsed.text:
        return
    for call in parsed.nodes_of("call_expression"):
        fn = call.child_by_field_name("function")
        if fn is None or fn.type != "member_expression":
            continue
        if parsed.text_of(fn.child_by_field_name("property")) != "forEach":
            continue
        if _is_async_callback(_first_arg(call)):
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, FOREACH_MSG)


def _promise_findings(parsed: ParsedFile) -> Iterator[Finding]:
    if "Promise" not in parsed.text or "async" not in parsed.text:
        return
    for expr in parsed.nodes_of("new_expression"):
        if parsed.text_of(expr.child_by_field_name("constructor")) != "Promise":
            continue
        if _is_async_callback(_first_arg(expr)):
            yield Finding(parsed.path, line_of(expr), CHECK_ID, Severity.ERROR, PROMISE_MSG)


def _regex_findings(parsed: ParsedFile) -> Iterator[Finding]:
    if "test" not in parsed.text and "exec" not in parsed.text:
        return
    if not (stateful := _module_stateful_regexes(parsed)):
        return
    seen: set[tuple[str, int]] = set()
    for call in parsed.nodes_of("call_expression"):
        fn = call.child_by_field_name("function")
        if fn is None or fn.type != "member_expression":
            continue
        prop = parsed.text_of(fn.child_by_field_name("property"))
        obj = fn.child_by_field_name("object")
        if prop not in REGEX_METHODS or obj is None or obj.type != "identifier":
            continue
        if (name := parsed.text_of(obj)) not in stateful or not _inside_function(call):
            continue
        line = line_of(call)
        if (name, line) in seen:
            continue
        seen.add((name, line))
        msg = f"module-level /g or /y RegExp '{name}' mutates lastIndex across calls; use matchAll() or a local RegExp"
        yield Finding(parsed.path, line, CHECK_ID, Severity.ERROR, msg)


def _is_silent_catch_handler(node: Node | None) -> bool:
    if node is None:
        return False
    target = _unwrap_parens(node)
    if target.type not in CALLBACK_KINDS:
        return False
    body = target.child_by_field_name("body")
    if body is None or body.type != "statement_block":
        return False
    return not any(c.type != "comment" for c in body.named_children)


def _is_dynamic_import_chain(parsed: ParsedFile, obj: Node | None) -> bool:
    return obj is not None and "import(" in (parsed.text_of(obj) or "")


def _silent_catch_findings(parsed: ParsedFile) -> Iterator[Finding]:
    if ".catch(" not in parsed.text:
        return
    for call in parsed.nodes_of("call_expression"):
        fn = call.child_by_field_name("function")
        if (
            fn is None
            or fn.type != "member_expression"
            or parsed.text_of(fn.child_by_field_name("property")) != "catch"
        ):
            continue
        if _is_dynamic_import_chain(parsed, fn.child_by_field_name("object")):
            continue
        if _is_silent_catch_handler(_first_arg(call)):
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, SILENT_CATCH_MSG)


def runtime_findings(parsed: ParsedFile) -> list[Finding]:
    return [
        *_foreach_findings(parsed),
        *_promise_findings(parsed),
        *_regex_findings(parsed),
        *_silent_catch_findings(parsed),
    ]
