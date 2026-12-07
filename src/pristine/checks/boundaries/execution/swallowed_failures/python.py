from collections import Counter
from collections.abc import Callable, Iterator
from functools import cache

lazy from tree_sitter import Node

from pristine.checks.boundaries.execution.swallowed_failures.handlers import (
    EXPECTED_EXCEPTIONS,
    NARROW_HINT,
    PROPAGATE_HINT,
    HandlerScope,
    asserts_failure,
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
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, all_nodes, module_statements
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import all_parameter_names

LOGGING_FUNCTIONS = frozenset(
    f"logging.{level}"
    for level in ("debug", "info", "warning", "warn", "error", "exception", "critical", "fatal", "log")
)
LOGGER_FACTORIES = frozenset(
    {"logging.getLogger", "structlog.get_logger", "structlog.getLogger", "structlog.stdlib.get_logger"}
)
LOGGER_DERIVATIONS = frozenset({"bind", "new", "opt", "getChild"})
BROAD_EXCEPTIONS = frozenset({"", "Exception", "BaseException"})
SILENT_BODIES = frozenset({"pass", "..."})
EMPTY_RESULT_BODIES = frozenset(
    {"continue", "return", "return None", "return []", "return {}", 'return ""', "return ''", "return ()"}
    | {"return set()", "return False"}
)
LOGGED_DEFAULTS = EMPTY_RESULT_BODIES - {"continue", "return"} | {"return 0"}


class LoggerResolver:
    def __init__(self, source: ParsedFile, pairs: list[tuple[str, Node]], params: list[str]) -> None:
        self.source = source
        shadowed = {target for target, _ in pairs} | set(params)
        self.bindings = {name: module for name, module in import_bindings(source).items() if name not in shadowed}
        self.loggers: set[str] = set()
        changed = True
        while changed:
            found = {target for target, value in pairs if self.is_logger(value)}
            changed = not found <= self.loggers
            self.loggers |= found
        self.loggers -= {target for target, value in pairs if not self.is_logger(value)} | set(params)

    def qualified(self, node: Node) -> str:
        return qualified_callee(compact_of(self.source, node), self.bindings) or ""

    def is_logger(self, node: Node) -> bool:
        if node.type != "call":
            return compact_of(self.source, node) in self.loggers or self.qualified(node) == "loguru.logger"
        fn = node.child_by_field_name("function")
        if fn is None:
            return False
        if self.qualified(fn) in LOGGER_FACTORIES:
            return True
        receiver = fn.child_by_field_name("object") if fn.type == "attribute" else None
        return (
            receiver is not None
            and self.source.text_of(fn.child_by_field_name("attribute")) in LOGGER_DERIVATIONS
            and self.is_logger(receiver)
        )

    def is_logging_callee(self, fn: Node) -> bool:
        receiver = fn.child_by_field_name("object") if fn.type == "attribute" else None
        return self.qualified(fn) in LOGGING_FUNCTIONS or (receiver is not None and self.is_logger(receiver))


def _default_constants(source: ParsedFile, counts: Counter[str], default_values: frozenset[str]) -> frozenset[str]:
    return frozenset(
        name
        for stmt in module_statements(source.root)
        if stmt.type == "assignment"
        and (left := stmt.child_by_field_name("left")) is not None
        and left.type == "identifier"
        and (right := stmt.child_by_field_name("right")) is not None
        and normalized(source, right) in default_values
        and counts[name := source.text_of(left) or ""] == 1
    )


def python_scope(source: ParsedFile, default_values: frozenset[str]) -> HandlerScope:
    by_type = source.nodes_by_type
    pairs = [
        (compact_of(source, left), right)
        for node in by_type.get("assignment", ())
        if (left := node.child_by_field_name("left")) is not None
        and (right := node.child_by_field_name("right")) is not None
    ]
    params = all_parameter_names(source)
    resolver = LoggerResolver(source, pairs, params)
    callees = {
        compact_of(source, fn)
        for node in by_type.get("call", ())
        if (fn := node.child_by_field_name("function")) is not None and resolver.is_logging_callee(fn)
    }
    defs = (
        source.text_of(n.child_by_field_name("name"))
        for kind in ("function_definition", "class_definition")
        for n in by_type.get(kind, ())
    )
    if "print" not in resolver.bindings and "print" not in {*defs, *(t for t, _ in pairs), *params}:
        callees.add("print")
    counts = Counter([target for target, _ in pairs] + params)
    return HandlerScope(frozenset(callees), _default_constants(source, counts, default_values))


def caught_names(parsed: ParsedFile, caught: Node | None) -> frozenset[str]:
    if caught is not None and caught.type == "as_pattern":
        caught = caught.named_children[0]
    if caught is None:
        return frozenset({""})
    return frozenset(name.strip().rsplit(".", 1)[-1] for name in normalized(parsed, caught).strip("()").split(","))


def falls_back(clause: Node) -> bool:
    attempt = clause.parent
    body = None if attempt is None else attempt.child_by_field_name("body")
    if attempt is None or body is None:
        return False
    return any(child.type == "else_clause" for child in attempt.named_children) or any(
        node.type == "return_statement" for node in all_nodes(body)
    )


def python_verdict(
    parsed: ParsedFile, clause: Node, names: frozenset[str], body: str | None
) -> tuple[Severity, str] | None:
    if body is None or (body not in SILENT_BODIES and body not in EMPTY_RESULT_BODIES):
        return None
    if asserts_failure(parsed, clause, names):
        return None
    is_broad = bool(names & BROAD_EXCEPTIONS)
    if body in SILENT_BODIES and is_broad:
        return Severity.ERROR, f"swallows every failure with '{body}'; catch only what this code can recover from"
    if body in SILENT_BODIES and not names <= EXPECTED_EXCEPTIONS and not falls_back(clause):
        return Severity.WARNING, f"discards the failure with '{body}'; {PROPAGATE_HINT}, or state it with suppress"
    if body in EMPTY_RESULT_BODIES and is_broad:
        return Severity.WARNING, f"turns every failure into '{body}'; {PROPAGATE_HINT}"
    return None


def logged_verdict(
    parsed: ParsedFile, names: frozenset[str], statements: list[Node], scope: Callable[[], HandlerScope]
) -> tuple[Severity, str] | None:
    if len(statements) <= 1 or not (names & BROAD_EXCEPTIONS):
        return None
    candidate = is_default_return_candidate(parsed, statements[-1], LOGGED_DEFAULTS)
    if candidate is None:
        return None
    log_fns = [fn for stmt in statements[:-1] if (fn := call_function(stmt)) is not None]
    if len(log_fns) != len(statements) - 1:
        return None
    result = logged_default(parsed, log_fns, candidate, LOGGED_DEFAULTS, scope())
    return (
        None
        if result is None
        else (Severity.WARNING, f"only logs, then does '{result}', which hides the failure; {NARROW_HINT}")
    )


def python_swallows(parsed: ParsedFile, clauses: list[Node]) -> Iterator[Finding]:
    scope = cache(lambda: python_scope(parsed, returned_values(LOGGED_DEFAULTS)))
    for clause in clauses:
        caught = clause.child_by_field_name("value")
        names, block = caught_names(parsed, caught), clause.named_children[-1]
        statements = statements_of(block)
        verdict = python_verdict(parsed, clause, names, body_text(parsed, statements)) or logged_verdict(
            parsed, names, statements, scope
        )
        if verdict is not None:
            head = "except" if caught is None else f"except {normalized(parsed, caught)}"
            yield swallow(parsed, clause, verdict[0], f"'{head}' {verdict[1]}")
