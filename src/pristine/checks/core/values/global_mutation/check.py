lazy from tree_sitter import Node

from pristine.checks.core.values.global_mutation.ownership import (
    is_lazy_initialization,
    is_registration,
    owned_collections,
)
from pristine.checks.core.values.global_mutation.writes import (
    CALLABLE_GLOBAL_KINDS,
    SCOPE_KINDS,
    Globals,
    Mutation,
    binding_spans_for,
    called_mutation,
    deleted_mutation,
    module_globals,
    written_target,
)
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, function_name, line_of, node_text
from pristine.syntax.python_scopes import ancestors

CHECK_ID, MIN_MUTATION_OCCURRENCES = "SAFE-10", 2
TEST_HOOKS = frozenset({"beforeEach", "beforeAll", "afterEach", "afterAll"})
LAZY_OPERATORS = frozenset({"??=", "||="})
FIX_HINT = "give the state an owner passed to its consumers and keep module-level values as read-only config"
REGISTRY_HINT = "write the registry as a dict literal in its owning module, listing every entry"


def enclosing_scopes(node: Node) -> list[Node]:
    return [ancestor for ancestor in ancestors(node) if ancestor.type in SCOPE_KINDS]


def is_test_setup(scope: Node) -> bool:
    parent = scope.parent
    if parent is None:
        return False
    if parent.type == "arguments" and parent.parent is not None:
        return node_text(parent.parent.child_by_field_name("function")) in TEST_HOOKS
    return parent.type == "decorated_definition" and any(
        "fixture" in (node_text(node) or "") for node in parent.named_children if node.type == "decorator"
    )


def lazily_initialized(parsed: ParsedFile) -> set[str]:
    if parsed.language == "python" or ("??=" not in parsed.text and "||=" not in parsed.text):
        return set()
    return {
        parsed.text_of(node.child_by_field_name("left")) or ""
        for node in parsed.nodes_of("augmented_assignment_expression")
        if parsed.text_of(node.child_by_field_name("operator")) in LAZY_OPERATORS
    }


def mutation_finding(path: str, mutation: Mutation, scope: Node) -> Finding:
    hint = REGISTRY_HINT if is_registration(mutation) else FIX_HINT
    message = f"function '{function_name(scope)}' {mutation.action} module-level '{mutation.name}'; {hint}"
    return Finding(path, line_of(mutation.node), CHECK_ID, Severity.ERROR, message)


def global_finding(path: str, statement: Node) -> Finding:
    scopes = enclosing_scopes(statement)
    scope_name = f"function '{function_name(scopes[0])}'" if scopes else "module level code"
    names = ", ".join(node_text(name) or "" for name in statement.named_children)
    message = f"{scope_name} rebinds module-level '{names}' through 'global'; {FIX_HINT}"
    return Finding(path, line_of(statement), CHECK_ID, Severity.ERROR, message)


def _python_mutations(parsed: ParsedFile, globals_kinds: Globals, *, has_callable: bool) -> list[Mutation]:
    by_type, read_text = parsed.nodes_by_type, parsed.text_of
    found = [
        m
        for kind in ("assignment", "augmented_assignment")
        for node in by_type.get(kind, ())
        if (m := written_target(node, node.child_by_field_name("left"), globals_kinds, read_text)) is not None
    ]
    found.extend(
        m
        for node in by_type.get("delete_statement", ())
        if (m := deleted_mutation(node, globals_kinds, read_text)) is not None
    )
    if has_callable:
        found.extend(
            m for node in by_type.get("call", ()) if (m := called_mutation(node, globals_kinds, read_text)) is not None
        )
    return found


def _script_mutations(parsed: ParsedFile, globals_kinds: Globals, *, has_callable: bool) -> list[Mutation]:
    by_type, read_text = parsed.nodes_by_type, parsed.text_of
    found = [
        m
        for kind in ("assignment_expression", "augmented_assignment_expression")
        for node in by_type.get(kind, ())
        if (m := written_target(node, node.child_by_field_name("left"), globals_kinds, read_text)) is not None
    ]
    found.extend(
        m
        for node in by_type.get("update_expression", ())
        if (m := written_target(node, node.child_by_field_name("argument"), globals_kinds, read_text)) is not None
    )
    if "delete" in parsed.text:
        found.extend(
            m
            for node in by_type.get("unary_expression", ())
            if (m := deleted_mutation(node, globals_kinds, read_text)) is not None
        )
    if has_callable:
        found.extend(
            m
            for node in by_type.get("call_expression", ())
            if (m := called_mutation(node, globals_kinds, read_text)) is not None
        )
    return found


def _raw_mutations(parsed: ParsedFile, globals_kinds: Globals) -> list[Mutation]:
    has_callable = any(not CALLABLE_GLOBAL_KINDS.isdisjoint(kinds) for kinds in globals_kinds.values())
    if parsed.language == "python":
        return _python_mutations(parsed, globals_kinds, has_callable=has_callable)
    return _script_mutations(parsed, globals_kinds, has_callable=has_callable)


def _is_shadowed(scopes: list[Node], spans: list[tuple[int, int]]) -> bool:
    return any(scope.start_byte <= sb and eb <= scope.end_byte for scope in scopes for sb, eb in spans)


def _collect_candidates(parsed: ParsedFile, globals_kinds: Globals) -> list[tuple[Mutation, list[Node]]]:
    scoped = [
        (mutation, scopes)
        for mutation in _raw_mutations(parsed, globals_kinds)
        if (scopes := enclosing_scopes(mutation.node))
    ]
    if not scoped:
        return []
    spans = binding_spans_for(parsed, {mutation.name for mutation, _ in scoped})
    candidates = [
        (mutation, scopes)
        for mutation, scopes in scoped
        if (name_spans := spans.get(mutation.name)) is None or not _is_shadowed(scopes, name_spans)
    ]
    if len(candidates) > 1:
        candidates.sort(key=lambda item: (item[0].node.start_byte, -item[0].node.end_byte))
    return candidates


def check_global_mutation(parsed: ParsedFile) -> list[Finding]:
    by_type = parsed.nodes_by_type
    if SCOPE_KINDS.isdisjoint(by_type) and "global_statement" not in by_type:
        return []
    if parsed.language != "python" and "variable_declarator" not in by_type:
        return []
    collected = module_globals(parsed)
    if collected is None:
        return []
    lazy_names = lazily_initialized(parsed) if collected else set[str]()
    text = parsed.text if parsed.is_ascii else None
    globals_kinds = {
        name: kinds
        for name, kinds in collected.items()
        if name not in lazy_names and (text is None or text.count(name) >= MIN_MUTATION_OCCURRENCES)
    }
    global_statements = parsed.nodes_of("global_statement") if parsed.language == "python" else []
    if not globals_kinds and not global_statements:
        return []
    candidates = _collect_candidates(parsed, globals_kinds) if globals_kinds else []
    owned = owned_collections([mutation for mutation, _ in candidates])
    findings = [
        mutation_finding(parsed.path, mutation, scopes[0])
        for mutation, scopes in candidates
        if mutation.name not in owned
        and not is_lazy_initialization(mutation)
        and not any(is_test_setup(scope) for scope in scopes)
    ]
    findings.extend(global_finding(parsed.path, node) for node in global_statements)
    return sorted(findings, key=lambda finding: finding.line)


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Global Mutation",
    summary=(
        "Module-level state written from functions: Python 'global' and in-place writes to module-level "
        "collections; JS/TS reassignment of top-level let/var and writes to top-level array, object, Map, "
        "or Set literals. A collection that a function reads before writing it (a memo) or that test setup resets "
        "is allowed. A registry filled by a function that stores a parameter and hands it back is reported."
    ),
    run=check_global_mutation,
)
