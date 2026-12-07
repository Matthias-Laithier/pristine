lazy from tree_sitter import Node

from pristine.clients.literals import string_content
from pristine.clients.script_imports import binding_targets, import_bindings, is_type_only_import
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, node_text, typed_nodes
from pristine.syntax.python_scopes import ancestors

LEXICAL_SCOPES = frozenset(
    {"program", "statement_block", "catch_clause", "for_statement", "for_in_statement", "switch_body"}
)
BINDING_FIELDS = {
    "pair_pattern": "value",
    "assignment_pattern": "left",
    "required_parameter": "pattern",
    "optional_parameter": "pattern",
    "object_assignment_pattern": "left",
}
DECLARATION_FIELDS = {
    "variable_declarator": "name",
    "assignment_expression": "left",
    "function_declaration": "name",
    "class_declaration": "name",
    "abstract_class_declaration": "name",
}
SCOPE_PARAM_FIELDS = {"catch_clause": "parameter", "for_in_statement": "left"}
DECLARING_SCOPES = FUNCTION_KINDS | LEXICAL_SCOPES
LOCAL_BOUNDARIES = FUNCTION_KINDS | {"class_declaration", "abstract_class_declaration", "class"}
VAR_SCOPES = FUNCTION_KINDS | {"program"}
PATTERN_CONTAINERS = frozenset({"object_pattern", "array_pattern", "rest_pattern", "formal_parameters"})
BOUND_IDENTIFIERS = frozenset({"identifier", "shorthand_property_identifier_pattern", "type_identifier"})


def _compute_script_bindings(parsed: ParsedFile) -> dict[str, str]:
    targets: dict[str, str] = {}
    for statement in typed_nodes(parsed, "import_statement"):
        source = string_content(statement.child_by_field_name("source"))
        if source is None or is_type_only_import(statement):
            continue
        for binding in import_bindings(statement):
            targets.update(binding_targets(binding, source, runtime_only=True))
    return targets


def script_bindings(parsed: ParsedFile) -> dict[str, str]:
    return parsed.shared(dict, _compute_script_bindings)


def enclosing_function(node: Node) -> Node | None:
    return next((scope for scope in ancestors(node) if scope.type in FUNCTION_KINDS), None)


def bound_names(pattern: Node | None) -> set[str]:
    names: set[str] = set()
    pending = [] if pattern is None else [pattern]
    while pending:
        current = pending.pop()
        if current.type in BOUND_IDENTIFIERS:
            names.add(node_text(current) or "")
        elif (field := BINDING_FIELDS.get(current.type)) is not None and (
            child := current.child_by_field_name(field)
        ) is not None:
            pending.append(child)
        elif current.type in PATTERN_CONTAINERS and current.named_child_count:
            children = current.named_children
            children.reverse()
            pending.extend(children)
    return names


def local_nodes(scope: Node, *, include_blocks: bool = False) -> list[Node]:
    if not scope.named_child_count:
        return []
    pending = list(scope.named_children)
    nodes: list[Node] = []
    while pending:
        node = pending.pop()
        nodes.append(node)
        boundary = node.type in LOCAL_BOUNDARIES or (not include_blocks and node.type in LEXICAL_SCOPES)
        if not boundary and node.named_child_count:
            pending.extend(node.named_children)
    return nodes


def imported_names(statement: Node) -> set[str]:
    if is_type_only_import(statement):
        return set()
    return {
        name for binding in import_bindings(statement) for name, _ in binding_targets(binding, "", runtime_only=True)
    }


def declaration_names(node: Node, *, include_imports: bool) -> set[str]:
    if node.type == "import_statement":
        return imported_names(node) if include_imports else set()
    return bound_names(node.child_by_field_name(DECLARATION_FIELDS.get(node.type, "")))


def function_var_names(node: Node) -> set[str]:
    if node.type == "for_in_statement" and node_text(node.child_by_field_name("kind")) == "var":
        return bound_names(node.child_by_field_name("left"))
    if node.type == "variable_declarator" and node.parent is not None and node.parent.type == "variable_declaration":
        return bound_names(node.child_by_field_name("name"))
    return set()


def _child_entries(node: Node, *, enters_block: bool) -> list[tuple[Node, bool]]:
    return [(child, enters_block) for child in node.named_children]


def _collect_scope_names(scope: Node, *, include_imports: bool, hoist_vars: bool, names: set[str]) -> None:
    if not scope.named_child_count:
        return
    pending: list[tuple[Node, bool]] = _child_entries(scope, enters_block=False)
    while pending:
        node, in_block = pending.pop()
        if not in_block:
            names |= declaration_names(node, include_imports=include_imports)
        if hoist_vars:
            names |= function_var_names(node)
        enters_block = in_block or node.type in LEXICAL_SCOPES
        if node.type not in LOCAL_BOUNDARIES and (not enters_block or hoist_vars) and node.named_child_count:
            pending.extend(_child_entries(node, enters_block=enters_block))


def scope_names(scope: Node, *, include_imports: bool) -> frozenset[str]:
    parameter = (
        scope.child_by_field_name("parameters") or scope.child_by_field_name("parameter")
        if scope.type in FUNCTION_KINDS
        else scope.child_by_field_name(SCOPE_PARAM_FIELDS.get(scope.type, ""))
    )
    names = bound_names(parameter)
    _collect_scope_names(scope, include_imports=include_imports, hoist_vars=scope.type in VAR_SCOPES, names=names)
    return frozenset(names)


class ScriptScopes:
    def __init__(self) -> None:
        self.names: dict[tuple[Node, bool], frozenset[str]] = {}

    def declared(self, scope: Node, *, include_imports: bool) -> frozenset[str]:
        key = scope, include_imports
        if key not in self.names:
            self.names[key] = scope_names(scope, include_imports=include_imports)
        return self.names[key]

    def is_shadowed(self, node: Node, name: str, *, include_imports: bool = True) -> bool:
        return any(
            scope.type in DECLARING_SCOPES and name in self.declared(scope, include_imports=include_imports)
            for scope in ancestors(node)
        )


def _new_script_scopes(_parsed: ParsedFile) -> ScriptScopes:
    return ScriptScopes()


def script_scopes(parsed: ParsedFile) -> ScriptScopes:
    return parsed.shared(ScriptScopes, _new_script_scopes)


def qualified_script_call(call: Node, bindings: dict[str, str], scopes: ScriptScopes) -> str | None:
    callee = node_text(call.child_by_field_name("function")) or ""
    head, _, tail = callee.partition(".")
    target = bindings.get(head)
    if target is None or scopes.is_shadowed(call, head, include_imports=False):
        return None
    return target + ("/" + tail.replace(".", "/") if tail else "")
