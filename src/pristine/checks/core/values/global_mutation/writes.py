from collections.abc import Callable
from dataclasses import dataclass

lazy from tree_sitter import Node

from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.nodes import FUNCTION_KINDS, SyntaxNode
from pristine.syntax.parsing import ParsedFile, top_level_statements
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors

type TextReader = Callable[[Node | None], str | None]

REBINDABLE, PYTHON_COLLECTION, REBIND_ACTION = "rebindable", "python_collection", "reassigns"
PYTHON_LITERALS = frozenset(
    {"list", "dictionary", "set", "list_comprehension", "dictionary_comprehension", "set_comprehension"}
)
PYTHON_BUILTIN_FACTORIES = frozenset({"dict", "list", "set"})
COLLECTIONS_FACTORIES = frozenset(
    {"collections.defaultdict", "collections.Counter", "collections.OrderedDict", "collections.deque"}
)
COLLECTIONS_TOKENS = ("defaultdict", "Counter", "OrderedDict", "deque")
JS_KINDS = {"array": "array", "object": "object", "Map": "collection", "Set": "collection"}
JS_REBINDABLE_KEYWORDS = frozenset({"let", "var"})
JS_DECLARATION_KINDS = frozenset({"lexical_declaration", "variable_declaration"})
BINDING_PARENTS = frozenset(
    {"parameters", "lambda_parameters", "pattern_list", "tuple_pattern", "list_splat_pattern", "as_pattern_target"}
    | {"dictionary_splat_pattern", "typed_parameter", "formal_parameters", "array_pattern", "object_pattern"}
    | {"pair_pattern", "rest_pattern", "assignment_pattern", "global_statement", "nonlocal_statement"}
)
BINDING_FIELDS = (
    dict.fromkeys(("assignment", "for_statement", "for_in_clause", "for_in_statement"), "left")
    | dict.fromkeys(("named_expression", "default_parameter", "typed_default_parameter", "variable_declarator"), "name")
    | dict.fromkeys(("required_parameter", "optional_parameter"), "pattern")
    | {"function_declaration": "name", "catch_clause": "parameter", "arrow_function": "parameter"}
)
SCOPE_KINDS = FUNCTION_KINDS | {"generator_function"}
METHODS_BY_KIND = {
    PYTHON_COLLECTION: frozenset(
        {"append", "extend", "insert", "add", "update", "setdefault", "pop", "popitem", "clear", "remove", "discard"}
    ),
    "array": frozenset({"push", "pop", "shift", "unshift", "splice", "sort", "reverse", "fill", "copyWithin"}),
    "collection": frozenset({"set", "delete", "clear", "add"}),
}
CALLABLE_GLOBAL_KINDS = frozenset(METHODS_BY_KIND)
ITEM_KINDS = frozenset({"subscript", "subscript_expression", "member_expression"})
METHOD_CALLEE_KINDS = frozenset({"attribute", "member_expression"})

type Globals = dict[str, frozenset[str]]


@dataclass(frozen=True)
class Mutation:
    node: SyntaxNode
    name: str
    action: str


def scope_of(node: Node) -> Node | None:
    return next((ancestor for ancestor in ancestors(node) if ancestor.type in SCOPE_KINDS), None)


def _is_py_collection(value: Node | None, imports: dict[str, str], read_text: TextReader) -> bool:
    if value is None:
        return False
    if value.type == "call":
        callee = read_text(value.child_by_field_name("function")) or ""
        return callee in PYTHON_BUILTIN_FACTORIES or (
            bool(imports) and qualified_callee(callee, imports) in COLLECTIONS_FACTORIES
        )
    return value.type in PYTHON_LITERALS


def _js_declared_kinds(keyword: str, declarator: Node, read_text: TextReader) -> frozenset[str]:
    value = declarator.child_by_field_name("value")
    if value is not None and value.type == "satisfies_expression":
        value = value.named_children[0]
    kinds = {REBINDABLE} if keyword in JS_REBINDABLE_KEYWORDS else set[str]()
    if value is not None:
        key = read_text(value.child_by_field_name("constructor")) if value.type == "new_expression" else value.type
        if (literal := JS_KINDS.get(key or "")) is not None:
            kinds.add(literal)
    return frozenset(kinds)


def _py_module_globals(parsed: ParsedFile) -> Globals:
    read_text = parsed.text_of
    pairs = [
        (left, stmt.child_by_field_name("right"))
        for stmt in top_level_statements(parsed)
        if stmt.type == "assignment"
        and (left := stmt.child_by_field_name("left")) is not None
        and left.type == "identifier"
    ]
    needs_imports = (
        any(r is not None and r.type == "call" for _, r in pairs)
        and "collections" in parsed.text
        and any(tok in parsed.text for tok in COLLECTIONS_TOKENS)
    )
    imports = import_bindings(parsed) if needs_imports else {}
    return {
        read_text(left) or "": frozenset({PYTHON_COLLECTION})
        for left, r in pairs
        if _is_py_collection(r, imports, read_text)
    }


def _script_module_globals(parsed: ParsedFile) -> Globals:
    read_text = parsed.text_of
    declarators = (
        (read_text(stmt.child(0)) or "", stmt.named_children)
        for stmt in top_level_statements(parsed)
        if stmt.type in JS_DECLARATION_KINDS
    )
    return {
        read_text(name) or "": kinds
        for keyword, nodes in declarators
        for node in nodes
        if node.type == "variable_declarator"
        and (kinds := _js_declared_kinds(keyword, node, read_text))
        and (name := node.child_by_field_name("name")) is not None
        and name.type == "identifier"
    }


def module_globals(parsed: ParsedFile) -> Globals | None:
    if parsed.language == "python":
        return _py_module_globals(parsed)
    return _script_module_globals(parsed) if parsed.language in SCRIPT_LANGUAGES else None


def _record_binding(
    spans: dict[str, list[tuple[int, int]]], node: Node | None, names: set[str], read_text: TextReader
) -> None:
    if node is not None and node.type == "identifier" and (name := read_text(node) or "") in names:
        spans.setdefault(name, []).append((node.start_byte, node.end_byte))


def binding_spans_for(parsed: ParsedFile, names: set[str]) -> dict[str, list[tuple[int, int]]]:
    by_type, read_text = parsed.nodes_by_type, parsed.text_of
    spans: dict[str, list[tuple[int, int]]] = {}
    for node in by_type.get("shorthand_property_identifier_pattern", ()):
        if node.parent is not None and (name := read_text(node) or "") in names:
            spans.setdefault(name, []).append((node.start_byte, node.end_byte))
    for parent in (p for kind in BINDING_PARENTS for p in by_type.get(kind, ())):
        for child in parent.named_children:
            _record_binding(spans, child, names, read_text)
    for kind, field in BINDING_FIELDS.items():
        for parent in by_type.get(kind, ()):
            _record_binding(spans, parent.child_by_field_name(field), names, read_text)
    return spans


def _lookup(globals_kinds: Globals, node: Node | None, read_text: TextReader) -> tuple[str, frozenset[str]] | None:
    if node is None or node.type != "identifier":
        return None
    name = read_text(node) or ""
    kinds = globals_kinds.get(name)
    return None if kinds is None else (name, kinds)


def written_target(node: Node, target: Node | None, globals_kinds: Globals, read_text: TextReader) -> Mutation | None:
    found = _lookup(globals_kinds, target, read_text)
    if found is not None and REBINDABLE in found[1]:
        return Mutation(node, found[0], REBIND_ACTION)
    if target is None or target.type not in ITEM_KINDS:
        return None
    root: Node | None = target
    while root is not None and root.type in ITEM_KINDS:
        root = root.child_by_field_name("value") or root.child_by_field_name("object")
    root_found = _lookup(globals_kinds, root, read_text)
    if root_found is not None and root_found[1] - {REBINDABLE}:
        return Mutation(node, root_found[0], "changes an item of")
    return None


def deleted_mutation(node: Node, globals_kinds: Globals, read_text: TextReader) -> Mutation | None:
    if node.type == "unary_expression" and read_text(node.child_by_field_name("operator")) != "delete":
        return None
    target = node.child_by_field_name("argument") or node.named_children[0]
    targets = target.named_children if target.type == "expression_list" else [target]
    return next(
        (m for each in targets if (m := written_target(node, each, globals_kinds, read_text)) is not None), None
    )


def called_mutation(node: Node, globals_kinds: Globals, read_text: TextReader) -> Mutation | None:
    callee = node.child_by_field_name("function")
    if callee is None or callee.type not in METHOD_CALLEE_KINDS:
        return None
    found = _lookup(globals_kinds, callee.child_by_field_name("object"), read_text)
    if found is None:
        return None
    name, kinds = found
    method = read_text(callee.child_by_field_name("attribute") or callee.child_by_field_name("property"))
    return (
        Mutation(node, name, f"calls .{method}() on")
        if any(method in METHODS_BY_KIND.get(k, ()) for k in kinds)
        else None
    )
