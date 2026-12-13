import re
from collections.abc import Callable

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.injection.scripts.imports import DEFAULT, NAMESPACE, script_imports
from pristine.clients.script_calls import bound_names
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, module_statements, node_text
from pristine.syntax.python_scopes import ancestors

NUMBER_CONVERSIONS = frozenset(["Number", "parseInt", "parseFloat"])
ESCAPING_EXPORTS = frozenset(
    {("dompurify", "sanitize"), ("isomorphic-dompurify", "sanitize"), ("sanitize-html", DEFAULT)}
    | {("escape-html", DEFAULT), ("lodash", "escape"), ("lodash-es", "escape"), ("lodash/escape", DEFAULT)}
    | {("he", "escape"), ("he", "encode")}
)
DEFAULT_OBJECT_PACKAGES = frozenset(["dompurify", "isomorphic-dompurify", "lodash", "he"])
CONSTANT_NAME = re.compile(r"_*[A-Z][A-Z0-9_]*")
REQUEST_ATTRIBUTES = frozenset(["GET", "POST", "META", "FILES", "COOKIES", "REQUEST"])
LITERAL_KINDS = frozenset(["string", "number", "true", "false", "null", "undefined"])
BUILT_KINDS = frozenset({"template_string", "binary_expression"})
TEXT_KINDS = frozenset({"string_fragment", "escape_sequence"})


def is_escaping_api(call: Node, parsed: ParsedFile) -> bool:
    fn = call.child_by_field_name("function")
    if fn is None:
        return False
    if parsed.text_of(fn) in NUMBER_CONVERSIONS:
        return True
    imports = script_imports(parsed)
    if fn.type == "identifier":
        return imports.get(parsed.text_of(fn) or "") in ESCAPING_EXPORTS
    source, imported = imports.get(parsed.text_of(fn.child_by_field_name("object")) or "", ("", ""))
    is_object = imported == NAMESPACE or (imported == DEFAULT and source in DEFAULT_OBJECT_PACKAGES)
    return (
        fn.type == "member_expression"
        and is_object
        and (source, parsed.text_of(fn.child_by_field_name("property")) or "") in ESCAPING_EXPORTS
    )


def is_trusted(node: Node, parsed: ParsedFile) -> bool:
    rule = _TRUST_RULES.get(node.type)
    return node.type in LITERAL_KINDS or (rule is not None and rule(node, parsed))


def declared_values(scope: Node, use: Node) -> list[Node]:
    use_name = node_text(use)
    return [
        value
        for stmt in scope.named_children
        if stmt.type == "lexical_declaration" and stmt.children[0].type == "const" and stmt.end_byte < use.start_byte
        for decl in stmt.named_children
        if node_text(decl.child_by_field_name("name")) == use_name
        and (value := decl.child_by_field_name("value")) is not None
    ]


def is_pure_literal(node: Node | None) -> bool:
    if node is None or node.type != "template_string":
        return node is not None and node.type in LITERAL_KINDS
    return all(child.type in TEXT_KINDS for child in node.named_children)


def _compute_module_literal_names(parsed: ParsedFile) -> frozenset[str]:
    return frozenset(
        parsed.text_of(decl.child_by_field_name("name")) or ""
        for stmt in module_statements(parsed.root)
        if stmt.children and stmt.children[0].type == "const"
        for decl in stmt.named_children
        if is_pure_literal(decl.child_by_field_name("value"))
    )


def _is_script_constant_ref(text: str) -> bool:
    parts = text.split(".")
    tail = parts[-1]
    if not CONSTANT_NAME.fullmatch(tail) or tail in REQUEST_ATTRIBUTES:
        return False
    return len(parts) == 1 or (bool(parts[0]) and parts[0][0].isupper())


def _is_script_param(node: Node, name: str) -> bool:
    for scope in ancestors(node):
        if scope.type not in FUNCTION_KINDS:
            continue
        params = scope.child_by_field_name("parameters") or scope.child_by_field_name("parameter")
        if name in bound_names(params):
            return True
    return False


def is_constant_name(node: Node, parsed: ParsedFile) -> bool:
    text = parsed.text_of(node) or ""
    if text in parsed.shared(frozenset, _compute_module_literal_names):
        return True
    if node.type != "identifier":
        return _is_script_constant_ref(text)
    if _is_script_param(node, text):
        return False
    values = next((found for scope in ancestors(node) if (found := declared_values(scope, node))), [])
    if values:
        return all(is_trusted(value, parsed) for value in values)
    return _is_script_constant_ref(text)


def call_parts(node: Node) -> tuple[Node | None, str | None, list[Node]]:
    fn, args = node.child_by_field_name("function"), node.child_by_field_name("arguments")
    listed = [] if args is None else args.named_children
    if fn is None or fn.type != "member_expression":
        return None, None, listed
    return fn.child_by_field_name("object"), node_text(fn.child_by_field_name("property")), listed


def is_literal_sequence(node: Node, parsed: ParsedFile) -> bool:
    if node.type == "array":
        return is_trusted(node, parsed)
    _, method, args = call_parts(node) if node.type == "call_expression" else (None, None, [])
    if method == "fill":
        return all(is_trusted(arg, parsed) for arg in args)
    bodies = [arg.child_by_field_name("body") for arg in args if arg.type == "arrow_function"]
    return method == "map" and len(bodies) == 1 and bodies[0] is not None and is_trusted(bodies[0], parsed)


def is_escaping_call(node: Node, parsed: ParsedFile) -> bool:
    if is_escaping_api(node, parsed):
        return True
    receiver, method, args = call_parts(node)
    return (
        method == "join"
        and receiver is not None
        and is_literal_sequence(receiver, parsed)
        and all(is_trusted(a, parsed) for a in args)
    )


def is_literal_composite(node: Node, parsed: ParsedFile) -> bool:
    return all(is_trusted(child, parsed) for child in node.named_children if child.type not in TEXT_KINDS)


_TRUST_RULES: dict[str, Callable[[Node, ParsedFile], bool]] = {
    "identifier": is_constant_name,
    "member_expression": is_constant_name,
    "call_expression": is_escaping_call,
    **dict.fromkeys(
        ("array", "parenthesized_expression", "binary_expression", "template_substitution", "template_string"),
        is_literal_composite,
    ),
}


def is_built(node: Node, parsed: ParsedFile) -> bool:
    if node.type in BUILT_KINDS:
        return not is_trusted(node, parsed)
    if node.type == "identifier":
        values = next((found for scope in ancestors(node) if (found := declared_values(scope, node))), [])
        return any(val.type in BUILT_KINDS and not is_trusted(val, parsed) for val in values)
    return False
