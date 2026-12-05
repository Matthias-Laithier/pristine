import re
from collections.abc import Callable, Iterator

lazy from tree_sitter import Node

from pristine.clients.literals import string_content
from pristine.clients.script_imports import binding_targets, import_bindings, is_type_only_import
from pristine.syntax.parsing import ParsedFile, module_statements, node_text
from pristine.syntax.python_scopes import ancestors

DEFAULT = "default"
NAMESPACE = "*"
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


def _required_imports(declarator: Node) -> Iterator[tuple[str, tuple[str, str]]]:
    value = declarator.child_by_field_name("value")
    if (
        value is None
        or value.type != "call_expression"
        or node_text(value.child_by_field_name("function")) != "require"
    ):
        return
    arguments = value.child_by_field_name("arguments")
    source = string_content(arguments.named_children[0]) if arguments and arguments.named_children else None
    pattern = declarator.child_by_field_name("name")
    if source is None or pattern is None:
        return
    if pattern.type == "identifier":
        yield node_text(pattern) or "", (source, DEFAULT)
    for child in pattern.named_children if pattern.type == "object_pattern" else ():
        local = child.child_by_field_name("value") or child
        yield node_text(local) or "", (source, node_text(child.child_by_field_name("key") or child) or "")


def _esm_imports(node: Node) -> Iterator[tuple[str, tuple[str, str]]]:
    source = string_content(node.child_by_field_name("source"))
    if source is None or is_type_only_import(node):
        return
    for binding in import_bindings(node):
        for local, target in binding_targets(binding, source, runtime_only=True):
            yield local, (source, NAMESPACE if binding.type == "namespace_import" else target[len(source) + 1 :])


def _compute_script_imports(parsed: ParsedFile) -> dict[str, tuple[str, str]]:
    by_type = parsed.nodes_by_type
    imports: dict[str, tuple[str, str]] = {}
    for node in by_type.get("import_statement", ()):
        imports.update(_esm_imports(node))
    if "require" in parsed.text:
        for node in by_type.get("variable_declarator", ()):
            imports.update(_required_imports(node))
    return imports


def script_imports(parsed: ParsedFile) -> dict[str, tuple[str, str]]:
    return parsed.shared(dict, _compute_script_imports)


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


def is_constant_name(node: Node, parsed: ParsedFile) -> bool:
    text = parsed.text_of(node) or ""
    if any(CONSTANT_NAME.fullmatch(s) for s in text.split(".") if s not in REQUEST_ATTRIBUTES) or text in parsed.shared(
        frozenset, _compute_module_literal_names
    ):
        return True
    if node.type != "identifier":
        return False
    values = next((found for scope in ancestors(node) if (found := declared_values(scope, node))), [])
    return bool(values) and all(is_trusted(value, parsed) for value in values)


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
    return node.type in BUILT_KINDS and not is_trusted(node, parsed)
