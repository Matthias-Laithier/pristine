lazy from tree_sitter import Node

from pristine.checks.core.values.global_mutation.ownership import (
    is_lazy_initialization,
    is_registration,
    owned_collections,
)
from pristine.checks.core.values.global_mutation.writes import (
    MUTATION_NODE_KINDS,
    SCOPE_KINDS,
    Mutation,
    binds_locally,
    find_mutation,
    module_globals,
)
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, function_name, line_of, node_text
from pristine.syntax.python_scopes import ancestors

CHECK_ID = "SAFE-10"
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
    if parsed.language == "python":
        return set()
    return {
        node_text(node.child_by_field_name("left")) or ""
        for node in parsed.nodes_of("augmented_assignment_expression")
        if node_text(node.child_by_field_name("operator")) in LAZY_OPERATORS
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


def check_global_mutation(parsed: ParsedFile) -> list[Finding]:
    collected = module_globals(parsed.language, parsed)
    if collected is None:
        return []
    lazy_names = lazily_initialized(parsed) if collected else set[str]()
    globals_kinds = {name: kinds for name, kinds in collected.items() if name not in lazy_names}
    global_statements = parsed.nodes_of("global_statement") if parsed.language == "python" else []
    if not globals_kinds and not global_statements:
        return []
    candidates = [
        (mutation, scopes)
        for node in (parsed.nodes_of(*MUTATION_NODE_KINDS) if globals_kinds else ())
        if (mutation := find_mutation(node, globals_kinds)) is not None
        and (scopes := enclosing_scopes(mutation.node))
        and not any(binds_locally(scope, mutation.name) for scope in scopes)
    ]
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
