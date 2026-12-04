from dataclasses import dataclass

lazy from tree_sitter import Node

from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.nodes import CALL_KINDS, FUNCTION_KINDS, SyntaxNode
from pristine.syntax.parsing import ParsedFile, all_nodes, module_statements, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors

REBINDABLE = "rebindable"
PYTHON_COLLECTION = "python_collection"
PYTHON_LITERALS = frozenset(
    {"list", "dictionary", "set", "list_comprehension", "dictionary_comprehension", "set_comprehension"}
)
PYTHON_BUILTIN_FACTORIES = frozenset({"dict", "list", "set"})
COLLECTIONS_FACTORIES = frozenset(
    {"collections.defaultdict", "collections.Counter", "collections.OrderedDict", "collections.deque"}
)
JS_KINDS = {"array": "array", "object": "object", "Map": "collection", "Set": "collection"}
JS_REBINDABLE_KEYWORDS = frozenset({"let", "var"})
JS_DECLARATION_KINDS = frozenset({"lexical_declaration", "variable_declaration"})
SCRIPT_LANGUAGE_SET = frozenset(SCRIPT_LANGUAGES)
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
BINDING_KINDS = frozenset({"identifier", "shorthand_property_identifier_pattern"})
SCOPE_KINDS = FUNCTION_KINDS | {"generator_function"}
METHODS_BY_KIND = {
    PYTHON_COLLECTION: frozenset(
        {"append", "extend", "insert", "add", "update", "setdefault", "pop", "popitem", "clear", "remove", "discard"}
    ),
    "array": frozenset({"push", "pop", "shift", "unshift", "splice", "sort", "reverse", "fill", "copyWithin"}),
    "collection": frozenset({"set", "delete", "clear", "add"}),
}
ITEM_KINDS = frozenset({"subscript", "subscript_expression", "member_expression"})
METHOD_CALLEE_KINDS = frozenset({"attribute", "member_expression"})
ASSIGN_KINDS = frozenset(
    {"assignment", "augmented_assignment", "assignment_expression", "augmented_assignment_expression"}
)
DELETE_KINDS = frozenset({"delete_statement", "unary_expression"})
MUTATION_NODE_KINDS = (*ASSIGN_KINDS, "update_expression", *DELETE_KINDS, *CALL_KINDS)
REBIND_ACTION = "reassigns"

type Globals = dict[str, frozenset[str]]


@dataclass(frozen=True)
class Mutation:
    node: SyntaxNode
    name: str
    action: str


def scope_of(node: Node) -> Node | None:
    return next((ancestor for ancestor in ancestors(node) if ancestor.type in SCOPE_KINDS), None)


def _is_py_collection(value: Node | None, imports: dict[str, str]) -> bool:
    if value is not None and value.type == "call":
        callee = node_text(value.child_by_field_name("function")) or ""
        return callee in PYTHON_BUILTIN_FACTORIES or qualified_callee(callee, imports) in COLLECTIONS_FACTORIES
    return value is not None and value.type in PYTHON_LITERALS


def _js_declared_kinds(keyword: str, declarator: Node) -> frozenset[str]:
    value = declarator.child_by_field_name("value")
    if value is not None and value.type == "satisfies_expression":
        value = value.named_children[0]
    key = (
        None
        if value is None
        else (node_text(value.child_by_field_name("constructor")) if value.type == "new_expression" else value.type)
    )
    literal = JS_KINDS.get(key or "")
    kinds = {REBINDABLE} if keyword in JS_REBINDABLE_KEYWORDS else set[str]()
    return frozenset(kinds | ({literal} if literal is not None else set[str]()))


def module_globals(language: str, parsed: ParsedFile) -> Globals | None:
    if language == "python":
        pairs = [
            (left, stmt.child_by_field_name("right"))
            for stmt in module_statements(parsed.root)
            if stmt.type == "assignment"
            and (left := stmt.child_by_field_name("left")) is not None
            and left.type == "identifier"
        ]
        imports = import_bindings(parsed) if any(r is not None and r.type == "call" for _, r in pairs) else {}
        return {
            node_text(left) or "": frozenset({PYTHON_COLLECTION}) for left, r in pairs if _is_py_collection(r, imports)
        }
    if language not in SCRIPT_LANGUAGE_SET:
        return None
    declared = [
        (node_text(name) or "", _js_declared_kinds(node_text(decl.children[0]) or "", d))
        for decl in module_statements(parsed.root)
        if decl.type in JS_DECLARATION_KINDS
        for d in decl.named_children
        if d.type == "variable_declarator"
        and (name := d.child_by_field_name("name")) is not None
        and name.type == "identifier"
    ]
    return {name: kinds for name, kinds in declared if kinds}


def binds_locally(scope: Node, name: str) -> bool:
    for node in all_nodes(scope):
        if node.type not in BINDING_KINDS or node_text(node) != name or (parent := node.parent) is None:
            continue
        field = BINDING_FIELDS.get(parent.type)
        if (
            node.type != "identifier"
            or parent.type in BINDING_PARENTS
            or (field is not None and parent.child_by_field_name(field) == node)
        ):
            return True
    return False


def _kinds_of(globals_kinds: Globals, node: Node | None) -> frozenset[str]:
    return (
        globals_kinds.get(node_text(node) or "", frozenset[str]())
        if node is not None and node.type == "identifier"
        else frozenset[str]()
    )


def _written_target(node: Node, target: Node | None, globals_kinds: Globals) -> Mutation | None:
    if REBINDABLE in _kinds_of(globals_kinds, target):
        return Mutation(node, node_text(target) or "", REBIND_ACTION)
    if target is None or target.type not in ITEM_KINDS:
        return None
    root: Node | None = target
    while root is not None and root.type in ITEM_KINDS:
        root = root.child_by_field_name("value") or root.child_by_field_name("object")
    return (
        Mutation(node, node_text(root) or "", "changes an item of")
        if _kinds_of(globals_kinds, root) - {REBINDABLE}
        else None
    )


def _deleted(node: Node, globals_kinds: Globals) -> Mutation | None:
    if node.type == "unary_expression" and node_text(node.child_by_field_name("operator")) != "delete":
        return None
    target = node.child_by_field_name("argument") or node.named_children[0]
    targets = target.named_children if target.type == "expression_list" else [target]
    return next((m for each in targets if (m := _written_target(node, each, globals_kinds)) is not None), None)


def _called(node: Node, globals_kinds: Globals) -> Mutation | None:
    callee = node.child_by_field_name("function")
    if callee is None or callee.type not in METHOD_CALLEE_KINDS:
        return None
    receiver = callee.child_by_field_name("object")
    if not (kinds := _kinds_of(globals_kinds, receiver)):
        return None
    method = node_text(callee.child_by_field_name("attribute") or callee.child_by_field_name("property"))
    return (
        Mutation(node, node_text(receiver) or "", f"calls .{method}() on")
        if any(method in METHODS_BY_KIND.get(k, ()) for k in kinds)
        else None
    )


def find_mutation(node: Node, globals_kinds: Globals) -> Mutation | None:
    kind = node.type
    if kind in ASSIGN_KINDS:
        return _written_target(node, node.child_by_field_name("left"), globals_kinds)
    if kind == "update_expression":
        return _written_target(node, node.child_by_field_name("argument"), globals_kinds)
    if kind in DELETE_KINDS:
        return _deleted(node, globals_kinds)
    return _called(node, globals_kinds) if kind in CALL_KINDS else None
