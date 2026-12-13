from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.clients.literals import string_content
from pristine.clients.script_imports import binding_targets, import_bindings, is_type_only_import
from pristine.syntax.parsing import ParsedFile, node_text

DEFAULT = "default"
NAMESPACE = "*"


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
