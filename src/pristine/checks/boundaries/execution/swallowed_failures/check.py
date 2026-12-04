from collections import Counter
from collections.abc import Callable, Iterator
from functools import cache

lazy from tree_sitter import Node

from pristine.checks.boundaries.execution.swallowed_failures.handlers import (
    CHECK_ID,
    NARROW_HINT,
    HandlerScope,
    body_text,
    logged_default,
    normalized,
    returned_values,
    swallow,
)
from pristine.checks.boundaries.execution.swallowed_failures.python import python_swallows
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.clients.script_calls import DECLARATION_FIELDS, bound_names, declaration_names
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile, compact_text, module_statements, node_text, root_of, typed_nodes

SCRIPT_EMPTY_BODIES = frozenset(
    {"", "return", "return null", "return undefined", "return []", "return {}", 'return ""', "return ''", "return ``"}
)
LOGGED_DEFAULTS = SCRIPT_EMPTY_BODIES - {"", "return"} | {"return false", "return 0"}
REQUIRED_TEXT = {"python": ("except",), **dict.fromkeys(SCRIPT_LANGUAGES, ("catch",))}


def script_bound_counts(source: Node | ParsedFile) -> Counter[str]:
    counts: Counter[str] = Counter()
    for node in typed_nodes(source, *DECLARATION_FIELDS, "formal_parameters", "import_statement"):
        names = bound_names(node) if node.type == "formal_parameters" else declaration_names(node, include_imports=True)
        counts.update(names)
    return counts


def script_logging_callees(source: Node | ParsedFile, names: Counter[str]) -> frozenset[str]:
    if names["console"]:
        return frozenset[str]()
    return frozenset(
        compact_text(fn)
        for node in typed_nodes(source, "call_expression")
        if (fn := node.child_by_field_name("function")) is not None
        and fn.type == "member_expression"
        and node_text(fn.child_by_field_name("object")) == "console"
    )


def script_default_constants(
    source: Node | ParsedFile, names: Counter[str], default_values: frozenset[str]
) -> frozenset[str]:
    declarators = (
        declarator
        for statement in module_statements(root_of(source))
        if statement.type == "lexical_declaration" and statement.children[0].type == "const"
        for declarator in statement.named_children
    )
    return frozenset(
        name_text
        for declarator in declarators
        if (name := declarator.child_by_field_name("name")) is not None
        and name.type == "identifier"
        and (value := declarator.child_by_field_name("value")) is not None
        and normalized(value) in default_values
        and names[name_text := node_text(name) or ""] == 1
    )


def script_scope(source: Node | ParsedFile, default_values: frozenset[str]) -> HandlerScope:
    names = script_bound_counts(source)
    return HandlerScope(script_logging_callees(source, names), script_default_constants(source, names, default_values))


def hidden_shape(body: Node, scope: Callable[[], HandlerScope]) -> str | None:
    text = body_text(body)
    if text == "":
        return "is empty"
    if text in SCRIPT_EMPTY_BODIES:
        return f"only does '{text}'"
    if text is not None:
        return None
    result = logged_default(body, LOGGED_DEFAULTS, scope())
    return None if result is None else f"only logs, then does '{result}'"


def script_swallows(parsed: ParsedFile) -> Iterator[Finding]:
    scope = cache(lambda: script_scope(parsed, returned_values(LOGGED_DEFAULTS)))
    for clause in parsed.nodes_of("catch_clause"):
        shape = hidden_shape(clause.child_by_field_name("body") or clause, scope)
        if shape is not None:
            yield swallow(
                parsed, clause, Severity.WARNING, f"catch block {shape}, which hides the failure; {NARROW_HINT}"
            )


def check_swallowed_failures(parsed: ParsedFile) -> list[Finding]:
    if parsed.language == "python":
        return list(python_swallows(parsed))
    if parsed.language in SCRIPT_LANGUAGES:
        return list(script_swallows(parsed))
    return []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Swallowed Failures",
    summary="Handlers that hide a failure: silent Python excepts and empty or empty-returning JS/TS/JSX/TSX catches.",
    run=requiring(mentions_any(REQUIRED_TEXT), check_swallowed_failures),
)
