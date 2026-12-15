lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.scattered_settings.python.annotations import (
    py_non_comment_children,
    unwrap_parens,
)
from pristine.syntax.parsing import ParsedFile, module_statements, node_text
from pristine.syntax.python_calls import qualified_callee
from pristine.syntax.python_scopes import ancestors
from pristine.syntax.python_strings import is_constant_string

SETTINGS_BASES = ("pydantic_settings", "pydantic.BaseSettings", "pydantic.v1.BaseSettings")
PYTHON_FN_SCOPES = frozenset({"function_definition", "lambda"})
IMPORT_OWNERS = PYTHON_FN_SCOPES | {"class_definition"}


def _is_within(qualified: str | None, modules: tuple[str, ...]) -> bool:
    return qualified is not None and any(qualified == m or qualified.startswith(f"{m}.") for m in modules)


def _plain_import_pair(child: Node) -> tuple[str, str] | None:
    if child.type == "dotted_name" and (name := node_text(child)) is not None:
        head = name.split(".", 1)[0]
        return head, head
    if child.type == "aliased_import":
        target = node_text(child.child_by_field_name("name"))
        alias = node_text(child.child_by_field_name("alias"))
        return (alias, target) if target is not None and alias is not None else None
    return None


def _plain_import_entries(stmt: Node) -> dict[str, str]:
    return dict(pair for child in stmt.named_children if (pair := _plain_import_pair(child)) is not None)


def _from_import_entries(stmt: Node) -> dict[str, str]:
    mod = stmt.child_by_field_name("module_name")
    if mod is None or (mod_text := node_text(mod)) is None:
        return {}
    prefix = mod_text if mod_text.endswith(".") else f"{mod_text}."
    entries: dict[str, str] = {}
    for entry in stmt.children_by_field_name("name"):
        orig = node_text(entry.child_by_field_name("name") or entry)
        local = node_text(entry.child_by_field_name("alias")) or orig
        if orig is not None and local is not None:
            entries[local] = f"{prefix}{orig}"
    return entries


def import_stmt_entries(stmt: Node) -> dict[str, str]:
    return _plain_import_entries(stmt) if stmt.type == "import_statement" else _from_import_entries(stmt)


def split_local_import_targets(stmt: Node) -> tuple[set[str], set[str]]:
    entries = import_stmt_entries(stmt)
    proven = {name for name, target in entries.items() if target in {"os.environ", "os.environb"}}
    return set(entries) - proven, proven


def scoped_import_bindings(parsed: ParsedFile) -> tuple[dict[str, str], dict[int, dict[str, str]]]:
    module_bindings: dict[str, str] = {}
    local_bindings: dict[int, dict[str, str]] = {}
    for stmt in parsed.nodes_of("import_statement", "import_from_statement"):
        entries = import_stmt_entries(stmt)
        if not entries:
            continue
        owner = next((scope for scope in ancestors(stmt) if scope.type in IMPORT_OWNERS), None)
        if owner is None:
            module_bindings.update(entries)
        elif owner.type != "class_definition":
            local_bindings.setdefault(owner.id, {}).update(entries)
    return module_bindings, local_bindings


def bindings_at(
    node: Node, module_bindings: dict[str, str], local_bindings: dict[int, dict[str, str]]
) -> dict[str, str]:
    if not local_bindings:
        return module_bindings
    chain_scopes = [
        scope.id for scope in ancestors(node) if scope.type in PYTHON_FN_SCOPES and scope.id in local_bindings
    ]
    if not chain_scopes:
        return module_bindings
    merged = dict(module_bindings)
    for scope_id in reversed(chain_scopes):
        merged.update(local_bindings[scope_id])
    return merged


def _string_literal_value(parsed: ParsedFile, node: Node) -> str | None:
    if not is_constant_string(node):
        return None
    if node.type == "concatenated_string":
        parts = [_string_literal_value(parsed, child) for child in py_non_comment_children(node)]
        return "".join(p for p in parts if p is not None) if all(p is not None for p in parts) else None
    return "".join(parsed.text_of(c) or "" for c in node.named_children if c.type == "string_content")


def module_string_constants(parsed: ParsedFile) -> dict[str, Node]:
    constants: dict[str, Node] = {}
    for stmt in module_statements(parsed.root):
        if stmt.type != "assignment":
            continue
        name = parsed.text_of(stmt.child_by_field_name("left"))
        value = stmt.child_by_field_name("right")
        if name is None or value is None:
            continue
        if is_constant_string(value):
            constants[name] = value
        else:
            constants.pop(name, None)
    return constants


def resolved_constant_key(parsed: ParsedFile, key: Node | None, constants: dict[str, Node]) -> str | None:
    unwrapped = unwrap_parens(key)
    literal = (
        constants.get(parsed.text_of(unwrapped) or "")
        if unwrapped is not None and unwrapped.type == "identifier"
        else unwrapped
    )
    return None if literal is None else _string_literal_value(parsed, literal)


def defines_settings_class(parsed: ParsedFile, bindings: dict[str, str]) -> bool:
    classes: dict[str, list[str]] = {}
    for node in parsed.nodes_of("class_definition"):
        bases = node.child_by_field_name("superclasses")
        classes[parsed.text_of(node.child_by_field_name("name")) or ""] = (
            [] if bases is None else [parsed.text_of(b) or "" for b in bases.named_children]
        )
    settings = {
        name
        for name, bases in classes.items()
        if any(_is_within(qualified_callee(base, bindings), SETTINGS_BASES) for base in bases)
    }
    pending = classes.keys() - settings
    while subclasses := {name for name in pending if not settings.isdisjoint(classes[name])}:
        settings |= subclasses
        pending -= subclasses
    return bool(settings)
