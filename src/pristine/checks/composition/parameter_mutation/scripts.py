from collections.abc import Set as AbstractSet

lazy from tree_sitter import Node

from pristine.checks.composition.parameter_mutation.python import mutation_finding
from pristine.clients.script_calls import bound_names
from pristine.reports.findings import Finding
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, function_name, node_text, unwrapped
from pristine.syntax.python_scopes import own_nodes

SCRIPT_LANGUAGES = frozenset({"typescript", "tsx"})
SCOPES = FUNCTION_KINDS | {"class_declaration", "class", "abstract_class_declaration"}
COLLECTION_TYPES = {"Array": "array", "Map": "map", "Record": "object"}
NULL_TYPES = frozenset({"null", "undefined"})
ARRAY_MUTATORS = frozenset(["push", "pop", "shift", "unshift", "splice", "sort", "reverse", "fill", "copyWithin"])
MAP_MUTATORS = frozenset(["set", "delete", "clear"])
MUTATORS = {"array": ARRAY_MUTATORS, "map": MAP_MUTATORS, "object": frozenset[str]()}
WRITES = {"assignment_expression": "left", "augmented_assignment_expression": "left", "update_expression": "argument"}
MUTATION_KINDS = frozenset(WRITES) | {"unary_expression", "call_expression"}
BINDINGS = {"variable_declarator": "name", "for_in_statement": "left", "catch_clause": "parameter"} | WRITES
EMPTY_SHADOWED = frozenset[str]()
DECLARATIONS = (
    dict.fromkeys(("variable_declarator", "function_declaration", "class_declaration", "enum_declaration"), "name")
    | dict.fromkeys(
        ("abstract_class_declaration", "type_alias_declaration", "interface_declaration", "type_parameter"), "name"
    )
    | dict.fromkeys(("required_parameter", "optional_parameter"), "pattern")
    | {"import_specifier": "alias"}
)


def collection_kind(node: Node, shadowed: AbstractSet[str]) -> str | None:
    if node.type in {"type_annotation", "parenthesized_type"} and len(node.named_children) == 1:
        return collection_kind(node.named_children[0], shadowed)
    if node.type == "union_type":
        members = [child for child in node.named_children if node_text(child) not in NULL_TYPES]
        return collection_kind(members[0], shadowed) if len(members) == 1 else None
    if node.type in {"array_type", "tuple_type"}:
        return "array"
    if node.type == "object_type":
        return "object"
    if node.type == "generic_type":
        name = node_text(node.child_by_field_name("name")) or ""
        return COLLECTION_TYPES.get(name) if name not in shadowed else None
    return None


def typed_parameters(function: Node, shadowed: AbstractSet[str]) -> dict[str, str]:
    parameters = function.child_by_field_name("parameters")
    if parameters is None:
        return {}
    return {
        node_text(name) or "": kind
        for group in parameters.named_children
        if (name := group.child_by_field_name("pattern")) is not None
        and name.type == "identifier"
        and (ann := group.child_by_field_name("type")) is not None
        and (kind := collection_kind(ann, shadowed)) is not None
    }


def _assigned_functions(declaration: Node) -> list[Node]:
    return [
        value
        for member in declaration.named_children
        if (value := member.child_by_field_name("value")) is not None
        and value.type in {"arrow_function", "function_expression"}
        and (name := member.child_by_field_name("name")) is not None
        and name.type == "identifier"
    ]


def module_functions(parsed: ParsedFile) -> list[Node]:
    functions: list[Node] = []
    for statement in parsed.root.named_children:
        declaration = unwrapped(statement) if statement.type == "export_statement" else statement
        if declaration.type == "function_declaration":
            functions.append(declaration)
        elif declaration.type in {"lexical_declaration", "variable_declaration"}:
            functions.extend(_assigned_functions(declaration))
    return functions


def declaration_names(node: Node) -> set[str]:
    target = node.child_by_field_name(DECLARATIONS.get(node.type, ""))
    if node.type == "import_specifier" and target is None:
        target = node.child_by_field_name("name")
    if node.type in {"import_clause", "namespace_import"}:
        return {node_text(child) or "" for child in node.named_children if child.type == "identifier"}
    if target is not None and target.type == "type_identifier":
        return {node_text(target) or ""}
    return bound_names(target)


def mutation(node: Node, parameters: dict[str, str]) -> str | None:
    if node.type == "call_expression":
        callee = node.child_by_field_name("function")
        receiver = (
            callee.child_by_field_name("object") if callee is not None and callee.type == "member_expression" else None
        )
        if callee is None or receiver is None or receiver.type != "identifier":
            return None
        name = node_text(receiver) or ""
        mutators = MUTATORS.get(parameters.get(name, ""), EMPTY_SHADOWED)
        return name if mutators and node_text(callee.child_by_field_name("property")) in mutators else None
    target = node.child_by_field_name(WRITES.get(node.type, ""))
    if node.type == "unary_expression" and node_text(node.child_by_field_name("operator")) == "delete":
        target = node.child_by_field_name("argument")
    if target is None or target.type not in {"member_expression", "subscript_expression"}:
        return None
    receiver = target.child_by_field_name("object")
    if receiver is None or receiver.type != "identifier":
        return None
    name = node_text(receiver)
    return name if parameters.get(name or "") in {"array", "object"} else None


def identifier_uses(parsed: ParsedFile) -> dict[str, list[Node]]:
    uses: dict[str, list[Node]] = {}
    for node in parsed.nodes_of("identifier", "shorthand_property_identifier"):
        uses.setdefault(parsed.text_of(node) or "", []).append(node)
    return uses


def shadowed_collections(parsed: ParsedFile) -> set[str]:
    if not any(name in parsed.text for name in COLLECTION_TYPES):
        return set()
    return {
        name
        for node in parsed.nodes_of(*DECLARATIONS, "import_clause", "namespace_import")
        for name in declaration_names(node)
        if name in COLLECTION_TYPES
    }


def callback_use(uses: dict[str, list[Node]], function: Node, name: str) -> bool:
    declaration = (
        function.parent.child_by_field_name("name")
        if function.parent is not None and function.parent.type == "variable_declarator"
        else function.child_by_field_name("name")
    )
    return any(
        node != declaration
        and (
            (parent := node.parent) is None
            or parent.type != "call_expression"
            or parent.child_by_field_name("function") != node
        )
        for node in uses.get(name, [])
    )


def candidate_mutations(function: Node, parameters: dict[str, str]) -> dict[str, Node]:
    first: dict[str, Node] = {}
    binding_nodes: list[Node] = []
    methods = {"array", "map"}.intersection(parameters.values())
    kinds = MUTATION_KINDS if methods else MUTATION_KINDS - {"call_expression"}
    for node in own_nodes(function, SCOPES):
        kind = node.type
        if kind in BINDINGS:
            binding_nodes.append(node)
        if kind in kinds and (parameter := mutation(node, parameters)) is not None:
            first.setdefault(parameter, node)
    if not first:
        return {}
    rebound = {
        name for node in binding_nodes for name in bound_names(node.child_by_field_name(BINDINGS.get(node.type, "")))
    }
    return {parameter: node for parameter, node in first.items() if parameter not in rebound}


def check_parameter_mutation(parsed: ParsedFile) -> list[Finding]:
    kinds = parsed.nodes_by_type.keys()
    if (
        parsed.language not in SCRIPT_LANGUAGES
        or parsed.is_test
        or kinds.isdisjoint({"array_type", "tuple_type", "object_type", "generic_type"})
        or kinds.isdisjoint(MUTATION_KINDS)
    ):
        return []
    candidates = [
        (function, name, first)
        for function in module_functions(parsed)
        if (parameters := typed_parameters(function, EMPTY_SHADOWED))
        and not (name := function_name(function)).startswith(("_", "test"))
        and (first := candidate_mutations(function, parameters))
    ]
    if not candidates:
        return []
    shadowed = shadowed_collections(parsed)
    uses = identifier_uses(parsed)
    return [
        mutation_finding(parsed.path, node, name, parameter)
        for function, name, first in candidates
        if not callback_use(uses, function, name)
        for allowed in (typed_parameters(function, shadowed) if shadowed else first,)
        for parameter, node in first.items()
        if parameter in allowed
    ]
