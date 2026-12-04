import re
from collections.abc import Callable, Iterator
from dataclasses import dataclass, field
from functools import cached_property, partial

lazy from tree_sitter import Node

from pristine.checks.core.placement.global_placement import references as refs
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.nodes import ANONYMOUS_FUNCTION_KINDS, CALL_KINDS
from pristine.syntax.parsing import ParsedFile, line_of, module_statements, node_text
from pristine.syntax.python_calls import import_bindings

CHECK_ID = "STR-5"
PYTHON = "python"
REFERENCE_FIELDS = ("value", "right", "type")
IMPORT_CALL_PREFIXES = ("require(", "import(", "await import(")
SPECIAL_NAME = re.compile(r"_|__\w*")
MESSAGE = "global '{names}' sits below a function or class; move it to the top of the file, right after the imports"


@dataclass(frozen=True)
class LanguageSpec:
    binding_kinds: tuple[str, ...]
    start_kinds: tuple[str, ...]


SCRIPT_SPEC = LanguageSpec(
    ("variable_declarator",), ("function_declaration", "generator_function_declaration", "class_declaration")
)
LANGUAGE_SPECS = dict.fromkeys(SCRIPT_LANGUAGES, SCRIPT_SPEC) | {
    PYTHON: LanguageSpec(("assignment",), ("function_definition", "class_definition")),
}


@dataclass
class Declaration:
    names: set[str]
    read_references: Callable[[], set[str]]

    @cached_property
    def references(self) -> set[str]:
        return self.read_references() - self.names


@dataclass
class ModuleState:
    parsed: ParsedFile
    started: bool = False
    declarations: list[Declaration] = field(default_factory=list)

    @cached_property
    def imports(self) -> dict[str, str]:
        return import_bindings(self.parsed) if self.parsed.language == PYTHON else {}


def bindings(node: Node, spec: LanguageSpec) -> list[Node]:
    return (
        [node] if node.type in spec.binding_kinds else [b for b in node.named_children if b.type in spec.binding_kinds]
    )


def value_of(binding: Node) -> Node | None:
    value = binding.child_by_field_name("value") or binding.child_by_field_name("right")
    if value is not None and value.type == "expression_list" and value.named_child_count == 1:
        return value.named_children[0]
    return value


def is_function_valued(value: Node | None) -> bool:
    arguments = value.child_by_field_name("arguments") if value is not None and value.type in CALL_KINDS else None
    candidates = [value, *([] if arguments is None else arguments.named_children)]
    return any(candidate is not None and candidate.type in ANONYMOUS_FUNCTION_KINDS for candidate in candidates)


def has_trailing_binding(statements: list[Node], spec: LanguageSpec) -> bool:
    started = False
    for item in statements:
        started = started or item.type in spec.start_kinds
        flags = [is_function_valued(value_of(binding)) for binding in bindings(item, spec)]
        if (started and False in flags) or (True in flags and False in flags[flags.index(True) + 1 :]):
            return True
        started = started or True in flags
    return False


def is_exempt(binding: Node, names: set[str], state: ModuleState) -> bool:
    if all(SPECIAL_NAME.fullmatch(name) for name in names):
        return True
    type_node = binding.child_by_field_name("type")
    value = value_of(binding)
    return (
        (node_text(type_node) or "").endswith("TypeAlias")
        or (node_text(value) or "").startswith(IMPORT_CALL_PREFIXES)
        or (type_node is None and refs.is_type_expression(value, state.imports))
    )


def dependency_suffix(declarations: list[Declaration], dependencies: set[str]) -> list[Declaration] | None:
    remaining = set(dependencies)
    for index in range(len(declarations) - 1, -1, -1):
        remaining -= declarations[index].names
        if not remaining:
            return declarations[index:]
    return None


def expand_related(
    related: set[str], declarations: list[Declaration], known_names: set[str], suffix: list[Declaration]
) -> set[str]:
    while not all(related & d.names for d in suffix):
        expanded = related | {
            name
            for declaration in declarations
            if related & declaration.names or related & declaration.references
            for name in declaration.names | (declaration.references & known_names)
        }
        if expanded == related:
            break
        related = expanded
    return related


def reads_adjacent_dependencies(binding: Node, state: ModuleState) -> bool:
    referenced = {
        name
        for field_name in REFERENCE_FIELDS
        for child in binding.children_by_field_name(field_name)
        for name in refs.identifiers(child)
    }
    known_names = {name for declaration in state.declarations for name in declaration.names}
    dependencies = referenced & known_names
    suffix = dependency_suffix(state.declarations, dependencies) if dependencies else None
    if suffix is None:
        return False
    related = expand_related(dependencies | refs.bound_names(binding), suffix, known_names, suffix)
    if all(related & d.names for d in suffix) or len(suffix) == len(state.declarations):
        return all(related & d.names for d in suffix)
    expanded = expand_related(related, state.declarations, known_names, suffix)
    return all(expanded & d.names for d in suffix)


def misplaced_bindings(item: Node, spec: LanguageSpec, state: ModuleState) -> Iterator[tuple[Node, set[str]]]:
    for binding in bindings(item, spec):
        names = refs.bound_names(binding)
        is_definition = is_function_valued(value_of(binding))
        if (
            state.started
            and not is_definition
            and names
            and not is_exempt(binding, names, state)
            and not reads_adjacent_dependencies(binding, state)
        ):
            yield binding, names
        state.started = state.started or is_definition
        if state.started and names:
            state.declarations.append(Declaration(names, partial(refs.identifiers, binding)))


def record_definition(item: Node, spec: LanguageSpec, state: ModuleState) -> None:
    state.started = state.started or item.type in spec.start_kinds
    if (
        state.started
        and not bindings(item, spec)
        and (names := {name for holder in (item, *item.named_children) for name in refs.bound_names(holder)})
    ):
        read_references = refs.script_references if spec is SCRIPT_SPEC else refs.module_references
        state.declarations.append(Declaration(names, partial(read_references, item)))


def check_global_placement(parsed: ParsedFile) -> list[Finding]:
    spec = LANGUAGE_SPECS.get(parsed.language)
    if spec is None or not has_trailing_binding(statements := list(module_statements(parsed.root)), spec):
        return []
    state = ModuleState(parsed)
    findings = []
    for item in statements:
        record_definition(item, spec, state)
        for binding, names in misplaced_bindings(item, spec, state):
            message = MESSAGE.format(names=", ".join(sorted(names)))
            findings.append(Finding(parsed.path, line_of(binding), CHECK_ID, Severity.WARNING, message))
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Global Placement",
    summary=(
        "Module-level variables and constants defined below the first function or class. Values immediately beside "
        "their dependencies, __all__, and type aliases (TypeAlias annotations, typing generics, unions, "
        "TypeVar, NewType, TypedDict and pydantic create_model calls) are allowed."
    ),
    run=check_global_placement,
)
