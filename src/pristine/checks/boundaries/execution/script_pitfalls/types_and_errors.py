from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.core.values.type_escapes import ASSERTION_KINDS, assertion_parts, remains_unknown
from pristine.reports.findings import Finding, Severity
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, line_of, owned_nodes, subtree_nodes

CHECK_ID = "SAFE-39"
TS_LANGUAGES = frozenset({"typescript", "tsx"})
SCRIPT_FUNC_KINDS = FUNCTION_KINDS | {"generator_function"}
RUNTIME_TS_KINDS = ("enum_declaration", "internal_module", "module")
EXEMPT_CAST_TARGETS = frozenset({"const", "unknown", "any"})
BUILTIN_ERROR_CTORS = frozenset(
    {
        "Error",
        "TypeError",
        "RangeError",
        "SyntaxError",
        "ReferenceError",
        "URIError",
        "EvalError",
        "AggregateError",
    }
)
ASSERTION_PART_COUNT = 2
ENUM_MSG = (
    "runtime TypeScript enum/namespace breaks erasableSyntaxOnly; use string literal unions or 'as const' objects"
)
OBJECT_AS_MSG = (
    "type assertion on object literal hides missing or excess fields; annotate the variable or use 'satisfies'"
)
CHAINED_AS_MSG = "chained type assertion bypasses type checking; validate or map explicitly"
PASSTHROUGH_MSG = "redundant catch clause only rethrows the caught error; remove the catch block"


def _unwrap_parens(node: Node) -> Node:
    while node.type == "parenthesized_expression" and node.named_child_count:
        if (inner := node.named_child(0)) is None:
            break
        node = inner
    return node


def _enum_namespace_findings(parsed: ParsedFile) -> Iterator[Finding]:
    if parsed.language not in TS_LANGUAGES:
        return
    if "enum" not in parsed.text and "namespace" not in parsed.text and "module" not in parsed.text:
        return
    for node in parsed.nodes_of(*RUNTIME_TS_KINDS):
        if node.parent is not None and node.parent.type == "ambient_declaration":
            continue
        yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.WARNING, ENUM_MSG)


def _is_excluded_target(parsed: ParsedFile, target: Node) -> bool:
    return (parsed.text_of(target) or "") in EXEMPT_CAST_TARGETS or remains_unknown(parsed, target)


def _is_chained_cast(parsed: ParsedFile, node: Node, expr: Node, target: Node) -> bool:
    if expr.type not in ASSERTION_KINDS or len(expr.named_children) < ASSERTION_PART_COUNT:
        return False
    if (node.parent is not None and node.parent.type in ASSERTION_KINDS) or (parsed.text_of(target) or "") == "const":
        return False
    _, inner_target = assertion_parts(expr)
    return not _is_excluded_target(parsed, inner_target)


def _is_empty_object(obj: Node) -> bool:
    return not any(child.type != "comment" for child in obj.named_children)


def _has_css_custom_prop(parsed: ParsedFile, obj: Node) -> bool:
    for child in obj.named_children:
        if child.type != "pair" or (key := child.child_by_field_name("key")) is None:
            continue
        if key.type == "computed_property_name" and key.named_child_count:
            key = key.named_child(0)
        if key is not None and (parsed.text_of(key) or "").strip("\"'`").startswith("--"):
            return True
    return False


def _is_exempt_object_cast(parsed: ParsedFile, obj: Node, target: Node) -> bool:
    if _is_excluded_target(parsed, target) or _is_empty_object(obj):
        return True
    return (parsed.text_of(target) or "").strip().endswith("CSSProperties") and _has_css_custom_prop(parsed, obj)


def _assertion_findings(parsed: ParsedFile) -> Iterator[Finding]:
    if parsed.language not in TS_LANGUAGES:
        return
    for node in parsed.nodes_of(*ASSERTION_KINDS):
        if len(node.named_children) < ASSERTION_PART_COUNT:
            continue
        expr, target = assertion_parts(node)
        if node.type == "as_expression" and expr.type == "object" and not _is_exempt_object_cast(parsed, expr, target):
            yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.WARNING, OBJECT_AS_MSG)
        if _is_chained_cast(parsed, node, expr, target):
            yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, CHAINED_AS_MSG)


def _is_passthrough_catch(parsed: ParsedFile, body: Node, err_name: str) -> bool:
    stmts = body.named_children
    if len(stmts) != 1 or stmts[0].type != "throw_statement" or not stmts[0].named_child_count:
        return False
    thrown = stmts[0].named_child(0)
    return thrown is not None and thrown.type == "identifier" and parsed.text_of(thrown) == err_name


def _is_err_ref(parsed: ParsedFile, node: Node, err_name: str) -> bool:
    if node.type == "shorthand_property_identifier":
        return parsed.text_of(node) == err_name
    if node.type != "identifier" or parsed.text_of(node) != err_name:
        return False
    parent = node.parent
    return parent is None or parent.type != "member_expression" or node != parent.child_by_field_name("property")


def _preserves_cause(parsed: ParsedFile, args: Node, err_name: str) -> bool:
    for node in subtree_nodes(args):
        if node.type == "pair" and parsed.text_of(node.child_by_field_name("key")) == "cause":
            return True
        if _is_err_ref(parsed, node, err_name):
            return True
    return False


def _lost_cause_throws(parsed: ParsedFile, body: Node, err_name: str) -> Iterator[Finding]:
    for node in owned_nodes(body, SCRIPT_FUNC_KINDS):
        if node.type != "throw_statement" or not node.named_child_count:
            continue
        thrown = _unwrap_parens(node.named_children[0])
        if thrown.type != "new_expression":
            continue
        ctor = parsed.text_of(thrown.child_by_field_name("constructor")) or ""
        if ctor not in BUILTIN_ERROR_CTORS:
            continue
        args = thrown.child_by_field_name("arguments")
        if args is None or not _preserves_cause(parsed, args, err_name):
            msg = f"preserve the original error with '{{ cause: {err_name} }}' when wrapping exceptions"
            yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.WARNING, msg)


def _try_catch_findings(parsed: ParsedFile) -> Iterator[Finding]:
    if "catch" not in parsed.text:
        return
    for clause in parsed.nodes_of("catch_clause"):
        param = clause.child_by_field_name("parameter")
        body = clause.child_by_field_name("body")
        if param is None or param.type != "identifier" or body is None:
            continue
        if (err_name := parsed.text_of(param)) is None:
            continue
        if _is_passthrough_catch(parsed, body, err_name):
            yield Finding(parsed.path, line_of(clause), CHECK_ID, Severity.WARNING, PASSTHROUGH_MSG)
        else:
            yield from _lost_cause_throws(parsed, body, err_name)


def types_and_error_findings(parsed: ParsedFile) -> list[Finding]:
    return [*_enum_namespace_findings(parsed), *_assertion_findings(parsed), *_try_catch_findings(parsed)]
