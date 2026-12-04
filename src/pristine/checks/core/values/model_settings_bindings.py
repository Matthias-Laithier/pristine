import re

lazy from tree_sitter import Node

from pristine.clients.libraries import SCRIPT_MODEL_CLIENTS
from pristine.clients.literals import string_content
from pristine.clients.script_calls import LEXICAL_SCOPES, bound_names
from pristine.clients.script_imports import import_bindings, is_type_only_import
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, node_text
from pristine.syntax.python_scopes import ancestors

TYPE_WRAPPERS = frozenset({"parenthesized_expression", "as_expression", "satisfies_expression"})
SCOPE_KINDS = LEXICAL_SCOPES | FUNCTION_KINDS
DECLARATION_FIELDS = (
    dict.fromkeys(
        ("variable_declarator", "function_declaration", "class_declaration", "abstract_class_declaration"), "name"
    )
    | dict.fromkeys(
        ("type_alias_declaration", "interface_declaration", "type_parameter", "function_expression"), "name"
    )
    | dict.fromkeys(("required_parameter", "optional_parameter"), "pattern")
    | {"catch_clause": "parameter", "for_in_statement": "left"}
)
TYPE_DECLARATIONS = frozenset({"type_alias_declaration", "interface_declaration", "type_parameter"})
CLASS_DECLARATIONS = frozenset({"class_declaration", "abstract_class_declaration"})
BINDING_NODE_KINDS = tuple(
    dict.fromkeys(("import_statement", *DECLARATION_FIELDS, *TYPE_DECLARATIONS, *FUNCTION_KINDS))
)
MODEL_FAMILIES = r"gpt|claude|mistral|gemini|llama|ministral|codestral|pixtral|magistral|devstral|voxtral"
MODEL_NAME = re.compile(MODEL_FAMILIES, re.IGNORECASE)


class ModelBindings:
    def __init__(self) -> None:
        self.values: dict[int, dict[str, Node]] = {}
        self.types: dict[int, dict[str, Node]] = {}
        self.runtime_imports, self.type_imports, self.assigned = set[int](), set[int](), set[int]()

    def resolve(self, use: Node, name: str, *, annotation: bool = False) -> Node | None:
        scopes = self.types if annotation else self.values
        holder: Node | None = use
        while holder is not None:
            if (binding := scopes.get(holder.id, {}).get(name)) is not None:
                return None if not annotation and binding.id in self.assigned else binding
            holder = holder.parent
        return None


def unwrapped(node: Node) -> Node:
    return unwrapped(node.named_children[0]) if node.type in TYPE_WRAPPERS and node.named_children else node


def declaration_scope(node: Node) -> Node:
    parent = node.parent
    function_local = (
        node.type in {"required_parameter", "optional_parameter", "type_parameter"}
        or (parent is not None and parent.type == "variable_declaration")
        or (node.type == "for_in_statement" and node_text(node.child_by_field_name("kind")) == "var")
    )
    kinds = FUNCTION_KINDS | {"program"} if function_local else SCOPE_KINDS
    return next((ancestor for ancestor in ancestors(node) if ancestor.type in kinds), node)


def register_import(statement: Node, bindings: ModelBindings) -> None:
    owner = declaration_scope(statement).id
    model_sdk = string_content(statement.child_by_field_name("source")) in SCRIPT_MODEL_CLIENTS
    stmt_type_only = is_type_only_import(statement)
    items = [
        item for b in import_bindings(statement) for item in (b.named_children if b.type == "named_imports" else (b,))
    ]
    for item in items:
        node = (
            next(iter(item.named_children), None)
            if item.type == "namespace_import"
            else item.child_by_field_name("alias") or item.child_by_field_name("name")
        )
        name = node_text(node or item) or ""
        bindings.types.setdefault(owner, {})[name] = item
        if model_sdk:
            bindings.type_imports.add(item.id)
        if stmt_type_only or is_type_only_import(item):
            continue
        bindings.values.setdefault(owner, {})[name] = item
        if model_sdk:
            bindings.runtime_imports.add(item.id)


def register_declaration(node: Node, bindings: ModelBindings) -> None:
    field = DECLARATION_FIELDS.get(node.type)
    if node.type in FUNCTION_KINDS:
        params, single = node.child_by_field_name("parameters"), node.child_by_field_name("parameter")
        all_params = (*(params.named_children if params else ()), *((single,) if single else ()))
        for param in all_params:
            bindings.values.setdefault(node.id, {}).update(dict.fromkeys(bound_names(param), param))
    names = (
        {node_text(node.child_by_field_name("name")) or ""}
        if node.type in TYPE_DECLARATIONS | CLASS_DECLARATIONS
        else (bound_names(node.child_by_field_name(field)) if field is not None else set())
    )
    if not names:
        return
    owns = node.type in {"catch_clause", "function_expression"} or (
        node.type == "for_in_statement" and node_text(node.child_by_field_name("kind")) != "var"
    )
    owner = node if owns or (node.type in FUNCTION_KINDS and field is None) else declaration_scope(node)
    tables = [bindings.types] if node.type in TYPE_DECLARATIONS else [bindings.values]
    if node.type in CLASS_DECLARATIONS:
        tables.append(bindings.types)
    for table in tables:
        table.setdefault(owner.id, {}).update(dict.fromkeys(names, node))


def model_bindings(parsed: ParsedFile) -> ModelBindings:
    bindings = ModelBindings()
    for node in parsed.nodes_of(*BINDING_NODE_KINDS):
        (register_import if node.type == "import_statement" else register_declaration)(node, bindings)
    bindings.assigned = {
        decl.id
        for node in parsed.nodes_of("assignment_expression", "augmented_assignment_expression", "update_expression")
        for name in bound_names(node.child_by_field_name("left") or node.child_by_field_name("argument"))
        if (decl := bindings.resolve(node, name)) is not None
    }
    return bindings


def literal_value(value: Node, bindings: ModelBindings) -> Node:
    value = unwrapped(value)
    if value.type not in {"identifier", "shorthand_property_identifier"}:
        return value
    decl = bindings.resolve(value, node_text(value) or "")
    name = None if decl is None else decl.child_by_field_name("name")
    if decl is None or name is None or name.type != "identifier" or (init := decl.child_by_field_name("value")) is None:
        return value
    return unwrapped(init)


def imported_reference(node: Node, bindings: ModelBindings, *, annotation: bool = False) -> bool:
    decl = bindings.resolve(node, (node_text(node) or "").split(".")[0], annotation=annotation)
    return decl is not None and decl.id in (bindings.type_imports if annotation else bindings.runtime_imports)


def sdk_annotation(node: Node, bindings: ModelBindings) -> bool:
    if node.type in {"type_identifier", "nested_type_identifier"}:
        return imported_reference(node, bindings, annotation=True)
    return node.type in {"type_annotation", "union_type", "parenthesized_type"} and any(
        sdk_annotation(child, bindings) for child in node.named_children
    )


def model_client(call: Node, bindings: ModelBindings) -> bool:
    fn = call.child_by_field_name("function")
    if fn is None:
        return False
    if imported_reference(fn, bindings):
        return True
    decl = bindings.resolve(call, (node_text(fn) or "").split(".")[0])
    pattern = None if decl is None else decl.child_by_field_name("name") or decl.child_by_field_name("pattern")
    if decl is None or pattern is None or pattern.type != "identifier":
        return False
    if (ann := decl.child_by_field_name("type")) is not None and sdk_annotation(ann, bindings):
        return True
    value = None if (raw := decl.child_by_field_name("value")) is None else unwrapped(raw)
    ctor = None if value is None else value.child_by_field_name("constructor") or value.child_by_field_name("function")
    return ctor is not None and imported_reference(ctor, bindings)


def script_options(call: Node) -> dict[str, Node]:
    args = call.child_by_field_name("arguments")
    first = unwrapped(args.named_children[0]) if args and args.named_children else None
    if first is None or first.type != "object":
        return {}
    pairs = {
        (node_text(e.child_by_field_name("key")) or "").strip("\"'"): v
        for e in first.named_children
        if e.type == "pair" and (v := e.child_by_field_name("value")) is not None
    }
    pairs.update((node_text(e) or "", e) for e in first.named_children if e.type == "shorthand_property_identifier")
    return pairs


def is_script_model(value: Node, *, is_client: bool) -> bool:
    text = (node_text(value) or "").strip("\"'`")
    literal = value.type == "string" or (
        value.type == "template_string" and not any(c.type == "template_substitution" for c in value.named_children)
    )
    return literal and bool(text) and (is_client or MODEL_NAME.search(text) is not None or "/" in text)


def is_script_tuned(value: Node, neutral: float) -> bool:
    try:
        return (
            value.type in {"number", "unary_expression"} and float((node_text(value) or "").replace("_", "")) != neutral
        )
    except ValueError:
        return False
