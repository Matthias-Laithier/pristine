lazy from tree_sitter import Node

from pristine.syntax.nodes import COMPREHENSION_KINDS, FUNCTION_KINDS, NESTED_SCOPE_KINDS
from pristine.syntax.parsing import all_nodes, node_text
from pristine.syntax.python_calls import IMPORT_KINDS, imported_names, qualified_callee
from pristine.syntax.python_scopes import own_nodes, parameters

LOCAL_BINDING_KINDS = frozenset(
    {"assignment", "augmented_assignment", "named_expression", "for_statement", "for_in_clause"}
    | {"function_definition", "class_definition", "as_pattern"}
)
REFERENCE_SCOPES = NESTED_SCOPE_KINDS | COMPREHENSION_KINDS
SCRIPT_SCOPE_KINDS = FUNCTION_KINDS | {"class_declaration", "class"}
MUTATION_TARGET_KINDS = frozenset({"attribute", "subscript", "member_expression", "subscript_expression"})
NAME_FIELDS = ("name", "left", "alias")
TYPING_MODULES = ("typing.", "typing_extensions.", "collections.abc.")
BUILTIN_TYPES = frozenset({"dict", "list", "set", "frozenset", "tuple", "type", "str", "int", "float", "bool", "bytes"})
TYPE_CONSTRUCTORS = frozenset(
    f"{module}{name}"
    for module in TYPING_MODULES[:2]
    for name in ("TypeVar", "ParamSpec", "TypeVarTuple", "NewType", "TypedDict", "NamedTuple")
) | {"pydantic.create_model"}
TYPE_REFERENCE_KINDS = frozenset({"identifier", "attribute"})


def identifiers(node: Node) -> set[str]:
    return {
        node_text(child) or ""
        for child in all_nodes(node)
        if "identifier" in child.type
        and (child.parent is None or child.parent.child_by_field_name("attribute") != child)
    }


def bound_names(binding: Node) -> set[str]:
    targets = [target for field_name in NAME_FIELDS for target in binding.children_by_field_name(field_name)]
    if any(target.type in MUTATION_TARGET_KINDS for target in targets):
        return set()
    return {name for target in targets for name in identifiers(target)}


def _signature_references(node: Node) -> set[str]:
    holders = [(node, ("superclasses", "return_type")), *((p, ("value", "type")) for p in parameters(node).values())]
    return {
        name
        for holder, fields in holders
        for field_name in fields
        for child in holder.children_by_field_name(field_name)
        for name in identifiers(child)
    }


def module_references(node: Node, shadowed: frozenset[str] = frozenset()) -> set[str]:
    if node.type not in REFERENCE_SCOPES:
        return identifiers(node) - shadowed
    body = node.child_by_field_name("body")
    members = list(own_nodes(node if node.type in COMPREHENSION_KINDS else body or node, REFERENCE_SCOPES))
    local = (
        set(parameters(node))
        | {n for m in members if m.type in LOCAL_BINDING_KINDS for n in bound_names(m)}
        | {n for m in members if m.type in IMPORT_KINDS for n in imported_names(m)}
    )
    masked = shadowed | local
    references = {
        node_text(m) or ""
        for m in members
        if m.type == "identifier" and (m.parent is None or m.parent.child_by_field_name("attribute") != m)
    } - masked
    for member in members:
        if member.type in REFERENCE_SCOPES:
            references |= module_references(member, shadowed if node.type == "class_definition" else frozenset(masked))
    return references | (_signature_references(node) - shadowed)


def _script_parameters(node: Node) -> set[str]:
    params = node.child_by_field_name("parameters")
    if params is None:
        param = node.child_by_field_name("parameter")
        return set() if param is None else identifiers(param)
    return {n for p in params.named_children for n in identifiers(p.child_by_field_name("pattern") or p)}


def script_references(node: Node, shadowed: frozenset[str] = frozenset()) -> set[str]:
    body = node.child_by_field_name("body")
    if body is None or node.type not in SCRIPT_SCOPE_KINDS:
        return identifiers(node) - shadowed
    members = list(own_nodes(body, SCRIPT_SCOPE_KINDS))
    local = _script_parameters(node) | {
        node_text(m.child_by_field_name("name")) or ""
        for m in members
        if m.type in {"variable_declarator", *SCRIPT_SCOPE_KINDS}
    }
    masked = shadowed | local
    found = {node_text(m) or "" for m in members if m.type in {"identifier", "shorthand_property_identifier"}} - masked
    for member in members:
        if member.type in SCRIPT_SCOPE_KINDS:
            found |= script_references(
                member, shadowed if node.type in {"class", "class_declaration"} else frozenset(masked)
            )
    return found


def _is_type_reference(node: Node | None, imports: dict[str, str]) -> bool:
    text = node_text(node) if node is not None and node.type in TYPE_REFERENCE_KINDS else None
    return text is not None and (
        text in BUILTIN_TYPES or (qualified_callee(text, imports) or "").startswith(TYPING_MODULES)
    )


def _union_members(node: Node) -> list[Node]:
    if node.type != "binary_operator" or node_text(node.child_by_field_name("operator")) != "|":
        return [node]
    return [member for side in ("left", "right") for member in _union_members(node.child_by_field_name(side) or node)]


def is_type_expression(node: Node | None, imports: dict[str, str]) -> bool:
    if node is None:
        return False
    if node.type == "subscript":
        return _is_type_reference(node.child_by_field_name("value"), imports)
    if node.type == "call":
        return qualified_callee(node_text(node.child_by_field_name("function")) or "", imports) in TYPE_CONSTRUCTORS
    if node.type == "binary_operator":
        members = _union_members(node)
        return len(members) > 1 and any(m.type == "none" or is_type_expression(m, imports) for m in members)
    return _is_type_reference(node, imports)
