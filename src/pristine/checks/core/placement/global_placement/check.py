import re
from collections.abc import Callable, Iterator
from dataclasses import dataclass, field
from functools import cached_property, partial

lazy from tree_sitter import Node

from pristine.checks.core.placement.global_placement import references as refs
from pristine.checks.core.placement.global_placement.dependencies import (
    Declaration,
    all_covered,
    dependency_suffix,
    expand_related,
)
from pristine.checks.core.placement.global_placement.identifier_index import indexed_identifiers
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.nodes import ANONYMOUS_FUNCTION_KINDS, CALL_KINDS
from pristine.syntax.parsing import ParsedFile, line_of, top_level_statements
from pristine.syntax.python_calls import import_bindings

CHECK_ID, PYTHON = "STR-5", "python"
REFERENCE_FIELDS = ("value", "right", "type")
IMPORT_CALL_PREFIXES = ("require(", "import(", "await import(")
IMPORT_PREFIX_LEN = max(len(prefix) for prefix in IMPORT_CALL_PREFIXES)
SPECIAL_NAME = re.compile(r"_|__\w*")
MESSAGE = "global '{names}' sits below a function or class; move it to the top of the file, right after the imports"


@dataclass(frozen=True)
class LanguageSpec:
    binding_kinds: tuple[str, ...]
    binding_containers: frozenset[str]
    start_kinds: tuple[str, ...]


SCRIPT_SPEC = LanguageSpec(
    ("variable_declarator",),
    frozenset({"lexical_declaration", "variable_declaration"}),
    ("function_declaration", "generator_function_declaration", "class_declaration"),
)
LANGUAGE_SPECS = dict.fromkeys(SCRIPT_LANGUAGES, SCRIPT_SPEC) | {
    PYTHON: LanguageSpec(("assignment",), frozenset(), ("function_definition", "class_definition")),
}


@dataclass
class ModuleState:
    parsed: ParsedFile
    started: bool = False
    declarations: list[Declaration] = field(default_factory=list)
    last_declarations: dict[str, int] = field(default_factory=dict)

    def add_declaration(self, node: Node, names: set[str], reader: Callable[[], set[str]]) -> None:
        src = self.parsed.text[node.start_byte : node.end_byte] if self.parsed.is_ascii else None
        self.last_declarations.update(dict.fromkeys(names, len(self.declarations)))
        self.declarations.append(Declaration(names, reader, src))

    @cached_property
    def imports(self) -> dict[str, str]:
        return import_bindings(self.parsed) if self.parsed.language == PYTHON else {}


def bindings(node: Node, spec: LanguageSpec) -> list[Node]:
    ntype = node.type
    if ntype in spec.binding_kinds:
        return [node]
    return [b for b in node.named_children if b.type in spec.binding_kinds] if ntype in spec.binding_containers else []


def value_of(binding: Node) -> Node | None:
    value = binding.child_by_field_name("value") or binding.child_by_field_name("right")
    if value is not None and value.type == "expression_list" and value.named_child_count == 1:
        return value.named_children[0]
    return value


def is_function_valued(value: Node | None) -> bool:
    if value is None:
        return False
    if value.type in ANONYMOUS_FUNCTION_KINDS:
        return True
    args = value.child_by_field_name("arguments") if value.type in CALL_KINDS else None
    return args is not None and any(child.type in ANONYMOUS_FUNCTION_KINDS for child in args.named_children)


def has_trailing_binding(statements: tuple[Node, ...], spec: LanguageSpec) -> bool:
    started = False
    for item in statements:
        kind = item.type
        started = started or kind in spec.start_kinds
        if kind not in spec.binding_kinds and kind not in spec.binding_containers:
            continue
        flags = [is_function_valued(value_of(binding)) for binding in bindings(item, spec)]
        if (started and False in flags) or (True in flags and False in flags[flags.index(True) + 1 :]):
            return True
        started = started or True in flags
    return False


def is_exempt(binding: Node, names: set[str], state: ModuleState) -> bool:
    if all(SPECIAL_NAME.fullmatch(name) for name in names):
        return True
    parsed, type_node = state.parsed, binding.child_by_field_name("type")
    if type_node is not None and (parsed.text_of(type_node) or "").endswith("TypeAlias"):
        return True
    value = value_of(binding)
    prefix = (
        ""
        if value is None
        else (
            parsed.text[value.start_byte : value.start_byte + IMPORT_PREFIX_LEN]
            if parsed.is_ascii
            else (parsed.text_of(value) or "")
        )
    )
    return prefix.startswith(IMPORT_CALL_PREFIXES) or (
        type_node is None and refs.is_type_expression(value, state.imports, parsed.text_of)
    )


def reads_adjacent_dependencies(binding: Node, names: set[str], state: ModuleState) -> bool:
    parsed, known_names = state.parsed, state.last_declarations.keys()
    if not known_names:
        return False
    dependencies = {
        name
        for field_name in REFERENCE_FIELDS
        for child in binding.children_by_field_name(field_name)
        for name in indexed_identifiers(child, parsed, known_names)
    }
    if not dependencies:
        return False
    suffix = dependency_suffix(state.declarations, dependencies, state.last_declarations)
    related = expand_related(dependencies | names, suffix, known_names, suffix)
    if all_covered(related, suffix):
        return True
    if len(suffix) == len(state.declarations):
        return False
    return all_covered(expand_related(related, state.declarations, known_names, suffix), suffix)


def misplaced_bindings(item_bindings: list[Node], state: ModuleState) -> Iterator[tuple[Node, set[str]]]:
    read_text = state.parsed.text_of
    for binding in item_bindings:
        names, is_definition = refs.bound_names(binding, read_text), is_function_valued(value_of(binding))
        if (
            state.started
            and not is_definition
            and names
            and not is_exempt(binding, names, state)
            and not reads_adjacent_dependencies(binding, names, state)
        ):
            yield binding, names
        state.started = state.started or is_definition
        if state.started and names:
            state.add_declaration(binding, names, partial(indexed_identifiers, binding, state.parsed))


def record_definition(item: Node, item_bindings: list[Node], spec: LanguageSpec, state: ModuleState) -> None:
    state.started = state.started or item.type in spec.start_kinds
    if not state.started or item_bindings:
        return
    read_text = state.parsed.text_of
    names = {name for holder in (item, *item.named_children) for name in refs.bound_names(holder, read_text)}
    if names:
        read_references = refs.script_references if spec is SCRIPT_SPEC else refs.module_references
        state.add_declaration(item, names, partial(read_references, item, read_text=read_text))


def check_global_placement(parsed: ParsedFile) -> list[Finding]:
    spec = LANGUAGE_SPECS.get(parsed.language)
    if spec is None or not has_trailing_binding(statements := top_level_statements(parsed), spec):
        return []
    state = ModuleState(parsed)
    findings = []
    for item in statements:
        item_bindings = bindings(item, spec)
        record_definition(item, item_bindings, spec, state)
        for binding, names in misplaced_bindings(item_bindings, state):
            message = MESSAGE.format(names=", ".join(sorted(names)))
            findings.append(Finding(parsed.path, line_of(binding), CHECK_ID, Severity.WARNING, message))
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Global Placement",
    summary=(
        "Module-level variables and constants defined below the first function or class. Values immediately beside "
        "their dependencies, dunder metadata, and type aliases (TypeAlias annotations, typing generics, unions, "
        "TypeVar, NewType, TypedDict and pydantic create_model calls) are allowed."
    ),
    run=check_global_placement,
)
