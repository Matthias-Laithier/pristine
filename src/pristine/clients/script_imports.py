from collections.abc import Iterator
from dataclasses import dataclass

lazy from tree_sitter import Node

from pristine.clients.literals import string_content
from pristine.syntax.parsing import ParsedFile, all_nodes, compact_text, line_of, node_text, typed_nodes

SCRIPT_LOADER_NAMES = frozenset({"require", "import"})
CALLING_KINDS = {"call_expression": "function", "new_expression": "constructor"}
THROW_KIND = "throw_statement"
DECLARATOR_KIND = "variable_declarator"
BINDING_KINDS = frozenset({"identifier", "shorthand_property_identifier_pattern"})


@dataclass(frozen=True)
class CalledReferences:
    callees: set[str]
    receivers: set[str]

    def calls_export(self, name: str) -> bool:
        return name in self.callees

    def calls_into_module(self, name: str) -> bool:
        return name in self.receivers


def called_references(source: Node | ParsedFile) -> CalledReferences:
    callees: set[str] = set()
    receivers: set[str] = set()
    for call in typed_nodes(source, *CALLING_KINDS):
        if call.parent is not None and call.parent.type == THROW_KIND:
            continue
        callee = compact_text(call.child_by_field_name(CALLING_KINDS[call.type]))
        callees.add(callee)
        parts = callee.split("(", 1)[0].split(".")
        prefix = parts[0]
        receivers.add(prefix)
        for part in parts[1:]:
            prefix = f"{prefix}.{part}"
            receivers.add(prefix)
    return CalledReferences(callees, receivers)


def is_type_only_import(statement: Node) -> bool:
    return any(child.type == "type" for child in statement.children)


def import_bindings(statement: Node) -> list[Node]:
    clause = next((child for child in statement.named_children if child.type == "import_clause"), None)
    return [] if clause is None else clause.named_children


def bound_name(binding: Node) -> str:
    if binding.type == "namespace_import":
        return node_text(next(iter(binding.named_children), None)) or ""
    return node_text(binding) or ""


def _named_binding_targets(binding: Node, source: str, *, runtime_only: bool) -> Iterator[tuple[str, str]]:
    for specifier in binding.named_children:
        if runtime_only and is_type_only_import(specifier):
            continue
        name = node_text(specifier.child_by_field_name("name")) or ""
        yield node_text(specifier.child_by_field_name("alias")) or name, f"{source}/{name}"


def binding_targets(binding: Node, source: str, *, runtime_only: bool = False) -> Iterator[tuple[str, str]]:
    if binding.type == "named_imports":
        yield from _named_binding_targets(binding, source, runtime_only=runtime_only)
    elif binding.type == "namespace_import":
        yield bound_name(binding), source
    else:
        yield bound_name(binding), f"{source}/default"


def named_import_targets(source: str, named_imports: Node, called: CalledReferences) -> Iterator[str]:
    for specifier in named_imports.named_children:
        local = specifier.child_by_field_name("alias") or specifier.child_by_field_name("name")
        if not is_type_only_import(specifier) and called.calls_export(node_text(local) or ""):
            yield f"{source}/{node_text(specifier.child_by_field_name('name'))}"


def script_import_targets(statement: Node, called: CalledReferences) -> Iterator[str]:
    source = string_content(statement.child_by_field_name("source"))
    if source is None or is_type_only_import(statement):
        return
    for binding in import_bindings(statement):
        if binding.type == "named_imports":
            yield from named_import_targets(source, binding, called)
        elif called.calls_into_module(bound_name(binding)):
            yield source


def is_used_load(call: Node, called: CalledReferences) -> bool:
    declarator = call.parent
    target = declarator.child_by_field_name("name") if declarator and declarator.type == DECLARATOR_KIND else None
    if target is None or target.type == "identifier":
        return target is not None and called.calls_into_module(node_text(target) or "")
    names = (node_text(node) or "" for node in all_nodes(target) if node.type in BINDING_KINDS)
    return any(map(called.calls_export, names))


def _loader_source(call: Node) -> str | None:
    if node_text(call.child_by_field_name("function")) not in SCRIPT_LOADER_NAMES:
        return None
    arguments = call.child_by_field_name("arguments")
    if arguments is None or arguments.named_child_count != 1:
        return None
    return string_content(arguments.named_children[0])


def _matches_packages(module: str, packages: frozenset[str] | None) -> bool:
    if packages is None or module in packages:
        return True
    index = module.find("/")
    while index != -1:
        if module[:index] in packages:
            return True
        index = module.find("/", index + 1)
    return False


def _candidate_source(node: Node) -> str | None:
    if node.type == "import_statement":
        return None if is_type_only_import(node) else string_content(node.child_by_field_name("source"))
    return _loader_source(node)


def script_import_modules(
    source: Node | ParsedFile, packages: frozenset[str] | None = None
) -> Iterator[tuple[str, int]]:
    candidates = [
        (node, module)
        for node in typed_nodes(source, "import_statement", "call_expression")
        if (module := _candidate_source(node)) is not None and _matches_packages(module, packages)
    ]
    if not candidates:
        return
    called = called_references(source)
    for node, module in candidates:
        targets = (
            list(script_import_targets(node, called))
            if node.type == "import_statement"
            else ([module] if is_used_load(node, called) else [])
        )
        yield from ((target, line_of(node)) for target in targets)
