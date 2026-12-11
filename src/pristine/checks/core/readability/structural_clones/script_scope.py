from pristine.checks.core.readability.function_clones.script_shapes import OWN_BOUNDARIES, STATEMENTS
from pristine.checks.core.readability.structural_clones.records import MINIMUM_FLAT_STATEMENTS, MINIMUM_STATEMENTS
from pristine.syntax.nodes import FUNCTION_KINDS, SyntaxNode

CONTROL_FLOW_KINDS = frozenset(
    {
        "if_statement",
        "for_statement",
        "for_in_statement",
        "while_statement",
        "do_statement",
        "try_statement",
        "switch_statement",
        "ternary_expression",
    }
)
NESTED_FUNCTIONS = FUNCTION_KINDS | {"generator_function"}
SCOPE_STOP = NESTED_FUNCTIONS | {"class_declaration", "class"}


class ScriptScope:
    __slots__ = ("assigned", "locals_pool", "params", "parent", "scope_id")

    def __init__(
        self, scope_id: int, params: dict[str, str], locals_pool: frozenset[str], parent: ScriptScope | None
    ) -> None:
        self.scope_id = scope_id
        self.params = params
        self.locals_pool = locals_pool
        self.parent = parent
        self.assigned: dict[str, str] = {}

    def resolve(self, name: str, used: list[str], seen: set[str]) -> str | None:
        slot = self.params.get(name)
        if slot is None and name in self.locals_pool:
            slot = self.assigned.get(name)
            if slot is None:
                slot = f"S{self.scope_id}:v{len(self.assigned)}"
                self.assigned[name] = slot
        if slot is None:
            return None if self.parent is None else self.parent.resolve(name, used, seen)
        if slot not in seen:
            seen.add(slot)
            used.append(name)
        return slot


def node_bytes(node: SyntaxNode, content: bytes) -> str:
    return content[node.start_byte : node.end_byte].decode(errors="replace")


def _compound_pattern(node: SyntaxNode, content: bytes, names: list[str]) -> str:
    kind = node.type
    if kind == "pair_pattern":
        key, value = node.child_by_field_name("key"), node.child_by_field_name("value")
        key_text = "" if key is None else node_bytes(key, content)
        return f"{key_text}:{'' if value is None else _pattern_shape(value, content, names)}"
    if kind == "object_assignment_pattern":
        left = node.child_by_field_name("left")
        return "" if left is None else f"{_pattern_shape(left, content, names)}="
    if kind == "object_pattern":
        return "{" + ",".join(_pattern_shape(child, content, names) for child in node.named_children) + "}"
    if kind == "array_pattern":
        return "[" + ",".join(_pattern_shape(child, content, names) for child in node.named_children) + "]"
    if kind == "rest_pattern":
        target = next(iter(node.named_children), None)
        return "..." + ("" if target is None else _pattern_shape(target, content, names))
    return kind


def _pattern_shape(node: SyntaxNode, content: bytes, names: list[str]) -> str:
    kind = node.type
    if kind == "identifier":
        text = node_bytes(node, content)
        if text == "this":
            return "this"
        names.append(text)
        return f"p{len(names) - 1}"
    if kind == "shorthand_property_identifier_pattern":
        text = node_bytes(node, content)
        names.append(text)
        return f"{text}:p{len(names) - 1}"
    if kind in {"required_parameter", "optional_parameter"}:
        pattern = node.child_by_field_name("pattern")
        suffix = "?" if kind == "optional_parameter" else ""
        return ("" if pattern is None else _pattern_shape(pattern, content, names)) + suffix
    if kind == "assignment_pattern":
        left = node.child_by_field_name("left")
        return ("" if left is None else _pattern_shape(left, content, names)) + "="
    return _compound_pattern(node, content, names)


def extract_params(function: SyntaxNode, content: bytes) -> tuple[list[str], str]:
    is_async = any(not child.is_named and node_bytes(child, content) == "async" for child in function.children)
    is_gen = "generator" in function.type or any(
        not child.is_named and node_bytes(child, content) == "*" for child in function.children
    )
    names: list[str] = []
    if (formal := function.child_by_field_name("parameters")) is not None:
        shapes = [_pattern_shape(child, content, names) for child in formal.named_children]
    elif (single := function.child_by_field_name("parameter")) is not None:
        shapes = [_pattern_shape(single, content, names)]
    else:
        shapes = []
    prefix = f"{'async' if is_async else 'sync'}:{'gen' if is_gen else 'fn'}"
    return names, f"{prefix}({','.join(shapes)})"


def collect_pattern_names(node: SyntaxNode | None, content: bytes) -> set[str]:
    if node is None:
        return set()
    names: list[str] = []
    _pattern_shape(node, content, names)
    return set(names)


def _declarator_names(declaration: SyntaxNode, content: bytes) -> set[str]:
    return {
        name
        for child in declaration.named_children
        if child.type == "variable_declarator"
        for name in collect_pattern_names(child.child_by_field_name("name"), content)
    }


def _decl_names(node: SyntaxNode, content: bytes, *, lexical_only: bool) -> set[str]:
    kind = node.type
    if kind == "lexical_declaration" or (not lexical_only and kind == "variable_declaration"):
        return _declarator_names(node, content)
    if (
        kind == "for_in_statement"
        and (decl_kind := node.child_by_field_name("kind")) is not None
        and (not lexical_only or node_bytes(decl_kind, content) != "var")
    ):
        return collect_pattern_names(node.child_by_field_name("left"), content)
    if kind in {"function_declaration", "generator_function_declaration"} and not lexical_only:
        name = node.child_by_field_name("name")
        return {node_bytes(name, content)} if name is not None and name.type == "identifier" else set()
    if kind == "class_declaration":
        name = node.child_by_field_name("name")
        return {node_bytes(name, content)} if name is not None and name.type == "identifier" else set()
    return set()


def _next_scope_children(node: SyntaxNode) -> list[SyntaxNode]:
    if node.type in SCOPE_STOP or node.type == "catch_clause":
        return []
    if node.type == "statement_block":
        return [child for child in node.named_children if child.type != "lexical_declaration"]
    return list(node.named_children)


def collect_function_locals(body: SyntaxNode, content: bytes) -> frozenset[str]:
    found: set[str] = set()
    pending = list(body.named_children)
    while pending:
        node = pending.pop()
        found.update(_decl_names(node, content, lexical_only=False))
        pending.extend(_next_scope_children(node))
    return frozenset(found)


def collect_block_lexical_locals(block: SyntaxNode, content: bytes) -> frozenset[str]:
    return frozenset(
        name
        for child in block.named_children
        if child.type in {"lexical_declaration", "class_declaration"}
        for name in _decl_names(child, content, lexical_only=True)
    )


def collect_for_loop_locals(node: SyntaxNode, content: bytes) -> frozenset[str]:
    if node.type == "for_in_statement":
        return frozenset(_decl_names(node, content, lexical_only=True))
    init = node.child_by_field_name("initializer")
    if init is None or init.type != "lexical_declaration":
        return frozenset[str]()
    return frozenset(_declarator_names(init, content))


def qualifies_script_complexity(body: SyntaxNode) -> bool:
    stmt_count, has_branch = 0, False
    pending = list(body.named_children)
    while pending:
        node = pending.pop()
        kind = node.type
        if kind.endswith("_statement") or kind in STATEMENTS:
            stmt_count += 1
        if kind in CONTROL_FLOW_KINDS:
            has_branch = True
        if (has_branch and stmt_count >= MINIMUM_STATEMENTS) or stmt_count >= MINIMUM_FLAT_STATEMENTS:
            return True
        if kind not in OWN_BOUNDARIES:
            pending.extend(node.named_children)
    return False
