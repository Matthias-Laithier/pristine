from collections.abc import Callable

lazy from tree_sitter import Node

from pristine.syntax.nodes import COMPREHENSION_KINDS, FUNCTION_KINDS, NESTED_SCOPE_KINDS
from pristine.syntax.parsing import node_text
from pristine.syntax.python_calls import IMPORT_KINDS, imported_names, qualified_callee
from pristine.syntax.python_scopes import own_nodes, parameters

type TextReader = Callable[[Node | None], str | None]

LOCAL_BINDING_KINDS = frozenset(
    {"assignment", "augmented_assignment", "named_expression", "for_statement", "for_in_clause"}
    | {"function_definition", "class_definition", "as_pattern"}
)
REFERENCE_SCOPES = NESTED_SCOPE_KINDS | COMPREHENSION_KINDS
SCRIPT_SCOPE_KINDS = FUNCTION_KINDS | {"class_declaration", "class"}
SCRIPT_LOCAL_KINDS = SCRIPT_SCOPE_KINDS | {"variable_declarator"}
SCRIPT_CLASS_KINDS = frozenset({"class", "class_declaration"})
SCRIPT_REF_KINDS = frozenset({"identifier", "shorthand_property_identifier"})
MUTATION_TARGET_KINDS = frozenset({"attribute", "subscript", "member_expression", "subscript_expression"})
NAME_FIELDS = ("name", "left", "alias")
SINGLE_NAME_FIELD = (
    dict.fromkeys(("assignment", "augmented_assignment", "for_statement", "for_in_clause"), "left")
    | dict.fromkeys(("variable_declarator", "function_definition", "class_definition", "function_declaration"), "name")
    | dict.fromkeys(("generator_function_declaration", "class_declaration", "named_expression"), "name")
    | {"as_pattern": "alias"}
)
TYPING_MODULES = ("typing.", "typing_extensions.", "collections.abc.")
BUILTIN_TYPES = frozenset({"dict", "list", "set", "frozenset", "tuple", "type", "str", "int", "float", "bool", "bytes"})
TYPE_CONSTRUCTORS = frozenset(
    f"{module}{name}"
    for module in TYPING_MODULES[:2]
    for name in ("TypeVar", "ParamSpec", "TypeVarTuple", "NewType", "TypedDict", "NamedTuple")
) | {"pydantic.create_model"}
TYPE_REFERENCE_KINDS = frozenset({"identifier", "attribute"})


def is_plain_identifier(node: Node) -> bool:
    parent = node.parent
    return parent is None or parent.type != "attribute" or parent.child_by_field_name("attribute") != node


def identifiers(node: Node, read_text: TextReader = node_text) -> set[str]:
    if node.type == "identifier":
        return {read_text(node) or ""} if is_plain_identifier(node) else set()
    found: set[str] = set()
    pending = [node]
    pop = pending.pop
    while pending:
        child = pop()
        if "identifier" in child.type and is_plain_identifier(child):
            found.add(read_text(child) or "")
        _push_children(child, pending)
    return found


def bound_names(binding: Node, read_text: TextReader = node_text) -> set[str]:
    if not binding.child_count:
        return set()
    single = SINGLE_NAME_FIELD.get(binding.type)
    targets = (
        binding.children_by_field_name(single)
        if single is not None
        else [target for field_name in NAME_FIELDS for target in binding.children_by_field_name(field_name)]
    )
    if len(targets) == 1:
        target = targets[0]
        if target.type == "identifier":
            return {read_text(target) or ""}
        return set() if target.type in MUTATION_TARGET_KINDS else identifiers(target, read_text)
    if any(target.type in MUTATION_TARGET_KINDS for target in targets):
        return set()
    return {name for target in targets for name in identifiers(target, read_text)}


def _signature_references(node: Node, params: dict[str, Node], read_text: TextReader) -> set[str]:
    holders = [(node, ("superclasses", "return_type")), *((p, ("value", "type")) for p in params.values())]
    return {
        name
        for holder, fields in holders
        for field_name in fields
        for child in holder.children_by_field_name(field_name)
        for name in identifiers(child, read_text)
    }


def _push_children(node: Node, pending: list[Node]) -> None:
    if (count := node.named_child_count) == 1 and (only := node.named_child(0)) is not None:
        pending.append(only)
    elif count > 1:
        children = node.named_children
        children.reverse()
        pending.extend(children)


def _scan_module_body(
    root: Node, local: set[str], raw_refs: set[str], nested: list[Node], read_text: TextReader
) -> None:
    if not root.named_child_count:
        return
    pending = root.named_children
    pending.reverse()
    pop = pending.pop
    while pending:
        member = pop()
        mtype = member.type
        if mtype == "identifier" and is_plain_identifier(member):
            raw_refs.add(read_text(member) or "")
            continue
        if mtype == "identifier":
            continue
        if mtype in LOCAL_BINDING_KINDS:
            local |= bound_names(member, read_text)
        elif mtype in IMPORT_KINDS:
            local |= imported_names(member)
        if mtype in REFERENCE_SCOPES:
            nested.append(member)
            continue
        _push_children(member, pending)


def module_references(
    node: Node, shadowed: frozenset[str] = frozenset(), read_text: TextReader = node_text
) -> set[str]:
    if node.type not in REFERENCE_SCOPES:
        return identifiers(node, read_text) - shadowed
    params = parameters(node)
    local, raw_refs, nested = set(params), set[str](), list[Node]()
    body = node if node.type in COMPREHENSION_KINDS else node.child_by_field_name("body") or node
    _scan_module_body(body, local, raw_refs, nested, read_text)
    masked = shadowed | local
    references = raw_refs - masked
    inner_shadowed = shadowed if node.type == "class_definition" else frozenset(masked)
    for member in nested:
        references |= module_references(member, inner_shadowed, read_text)
    return references | (_signature_references(node, params, read_text) - shadowed)


def _script_parameters(node: Node, read_text: TextReader) -> set[str]:
    params = node.child_by_field_name("parameters")
    if params is None:
        param = node.child_by_field_name("parameter")
        return set() if param is None else identifiers(param, read_text)
    return {n for p in params.named_children for n in identifiers(p.child_by_field_name("pattern") or p, read_text)}


def script_references(
    node: Node, shadowed: frozenset[str] = frozenset(), read_text: TextReader = node_text
) -> set[str]:
    body = node.child_by_field_name("body")
    if body is None or node.type not in SCRIPT_SCOPE_KINDS:
        return identifiers(node, read_text) - shadowed
    local, raw_refs, nested = _script_parameters(node, read_text), set[str](), list[Node]()
    for member in own_nodes(body, SCRIPT_SCOPE_KINDS):
        mtype = member.type
        if mtype in SCRIPT_REF_KINDS:
            raw_refs.add(read_text(member) or "")
            continue
        if mtype in SCRIPT_LOCAL_KINDS:
            local.add(read_text(member.child_by_field_name("name")) or "")
        if mtype in SCRIPT_SCOPE_KINDS:
            nested.append(member)
    masked = shadowed | local
    found = raw_refs - masked
    inner_shadowed = shadowed if node.type in SCRIPT_CLASS_KINDS else frozenset(masked)
    for member in nested:
        found |= script_references(member, inner_shadowed, read_text)
    return found


def _is_type_reference(node: Node | None, imports: dict[str, str], read_text: TextReader) -> bool:
    text = read_text(node) if node is not None and node.type in TYPE_REFERENCE_KINDS else None
    return text is not None and (
        text in BUILTIN_TYPES or (qualified_callee(text, imports) or "").startswith(TYPING_MODULES)
    )


def _union_members(node: Node, read_text: TextReader) -> list[Node]:
    if node.type != "binary_operator" or read_text(node.child_by_field_name("operator")) != "|":
        return [node]
    return [
        member
        for side in ("left", "right")
        for member in _union_members(node.child_by_field_name(side) or node, read_text)
    ]


def is_type_expression(node: Node | None, imports: dict[str, str], read_text: TextReader = node_text) -> bool:
    if node is None:
        return False
    if node.type == "subscript":
        return _is_type_reference(node.child_by_field_name("value"), imports, read_text)
    if node.type == "call":
        return qualified_callee(read_text(node.child_by_field_name("function")) or "", imports) in TYPE_CONSTRUCTORS
    if node.type == "binary_operator":
        members = _union_members(node, read_text)
        return len(members) > 1 and any(m.type == "none" or is_type_expression(m, imports, read_text) for m in members)
    return _is_type_reference(node, imports, read_text)
