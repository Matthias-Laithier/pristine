from collections import Counter
from collections.abc import Callable, Iterator
from functools import cache

lazy from tree_sitter import Node

from pristine.checks.boundaries.execution.swallowed_failures.handlers import (
    CHECK_ID,
    NARROW_HINT,
    HandlerScope,
    body_text,
    call_function,
    compact_of,
    is_default_return_candidate,
    logged_default,
    normalized,
    returned_values,
    statements_of,
    swallow,
)
from pristine.checks.boundaries.execution.swallowed_failures.python import python_swallows
from pristine.checks.definitions import FileCheck
from pristine.clients.script_calls import DECLARATION_FIELDS, bound_names, declaration_names
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile, module_statements

SCRIPT_EMPTY_BODIES = frozenset(
    {"", "return", "return null", "return undefined", "return []", "return {}", 'return ""', "return ''", "return ``"}
)
LOGGED_DEFAULTS = SCRIPT_EMPTY_BODIES - {"", "return"} | {"return false", "return 0"}


def script_bound_counts(source: ParsedFile) -> Counter[str]:
    by_type = source.nodes_by_type
    counts: Counter[str] = Counter()
    for kind in (*DECLARATION_FIELDS, "formal_parameters", "import_statement"):
        for node in by_type.get(kind, ()):
            names = bound_names(node) if kind == "formal_parameters" else declaration_names(node, include_imports=True)
            counts.update(names)
    return counts


def script_logging_callees(source: ParsedFile, names: Counter[str]) -> frozenset[str]:
    if names["console"]:
        return frozenset[str]()
    return frozenset(
        compact_of(source, fn)
        for node in source.nodes_by_type.get("call_expression", ())
        if (fn := node.child_by_field_name("function")) is not None
        and fn.type == "member_expression"
        and source.text_of(fn.child_by_field_name("object")) == "console"
    )


def script_default_constants(source: ParsedFile, names: Counter[str], default_values: frozenset[str]) -> frozenset[str]:
    declarators = (
        declarator
        for statement in module_statements(source.root)
        if statement.type == "lexical_declaration" and statement.children[0].type == "const"
        for declarator in statement.named_children
    )
    return frozenset(
        name_text
        for declarator in declarators
        if (name := declarator.child_by_field_name("name")) is not None
        and name.type == "identifier"
        and (value := declarator.child_by_field_name("value")) is not None
        and normalized(source, value) in default_values
        and names[name_text := source.text_of(name) or ""] == 1
    )


def script_scope(source: ParsedFile, default_values: frozenset[str]) -> HandlerScope:
    names = script_bound_counts(source)
    return HandlerScope(script_logging_callees(source, names), script_default_constants(source, names, default_values))


def _console_log_fns(parsed: ParsedFile, statements: list[Node]) -> list[Node] | None:
    fns: list[Node] = []
    for stmt in statements:
        fn = call_function(stmt)
        if (
            fn is None
            or fn.type != "member_expression"
            or parsed.text_of(fn.child_by_field_name("object")) != "console"
        ):
            return None
        fns.append(fn)
    return fns


def hidden_shape(parsed: ParsedFile, body: Node, scope: Callable[[], HandlerScope]) -> str | None:
    statements = statements_of(body)
    text = body_text(parsed, statements)
    if text == "":
        return "is empty"
    if text in SCRIPT_EMPTY_BODIES:
        return f"only does '{text}'"
    if text is not None:
        return None
    candidate = is_default_return_candidate(parsed, statements[-1], LOGGED_DEFAULTS)
    if candidate is None or (log_fns := _console_log_fns(parsed, statements[:-1])) is None:
        return None
    result = logged_default(parsed, log_fns, candidate, LOGGED_DEFAULTS, scope())
    return None if result is None else f"only logs, then does '{result}'"


def script_swallows(parsed: ParsedFile, clauses: list[Node]) -> Iterator[Finding]:
    scope = cache(lambda: script_scope(parsed, returned_values(LOGGED_DEFAULTS)))
    for clause in clauses:
        shape = hidden_shape(parsed, clause.child_by_field_name("body") or clause, scope)
        if shape is not None:
            yield swallow(
                parsed, clause, Severity.WARNING, f"catch block {shape}, which hides the failure; {NARROW_HINT}"
            )


def check_swallowed_failures(parsed: ParsedFile) -> list[Finding]:
    if parsed.language == "python":
        clauses = parsed.nodes_by_type.get("except_clause")
        return list(python_swallows(parsed, clauses)) if clauses is not None else []
    if parsed.language in SCRIPT_LANGUAGES:
        clauses = parsed.nodes_by_type.get("catch_clause")
        return list(script_swallows(parsed, clauses)) if clauses is not None else []
    return []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Swallowed Failures",
    summary="Handlers that hide a failure: silent Python excepts and empty or empty-returning JS/TS/JSX/TSX catches.",
    run=check_swallowed_failures,
)
