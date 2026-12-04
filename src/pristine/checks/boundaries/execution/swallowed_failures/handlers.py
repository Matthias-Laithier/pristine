from dataclasses import dataclass

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.nodes import CALL_KINDS, COMMENT_KINDS
from pristine.syntax.parsing import ParsedFile, compact_text, line_of, node_text

CHECK_ID = "SAFE-4"
PROPAGATE_HINT = "handle it, translate it while keeping the cause, or let it propagate"
NARROW_HINT = "narrow the catch to the expected error, or let the failure propagate"
RETURN_KEYWORD = "return "
EXPRESSION_STATEMENT = "expression_statement"
EXPECTED_EXCEPTIONS = frozenset(
    {"FileNotFoundError", "FileExistsError", "ProcessLookupError", "StopIteration", "StopAsyncIteration"}
    | {"CancelledError", "ImportError", "ModuleNotFoundError", "NameError", "KeyboardInterrupt", "EOFError", "Empty"}
    | {"QueueEmpty"}
)
FAILING_ASSERTIONS = frozenset({"fail", "pytest.fail"})
ASSERTION_CATCHERS = frozenset({"", "BaseException", "AssertionError"})


@dataclass(frozen=True)
class HandlerScope:
    logging_callees: frozenset[str]
    default_constants: frozenset[str]


def swallow(parsed: ParsedFile, node: Node, severity: Severity, message: str) -> Finding:
    return Finding(parsed.path, line_of(node), CHECK_ID, severity, message)


def normalized(node: Node) -> str:
    return " ".join((node_text(node) or "").split()).rstrip(";")


def statements_of(body: Node) -> list[Node]:
    return [child for child in body.named_children if child.type not in COMMENT_KINDS]


def body_text(body: Node) -> str | None:
    statements = statements_of(body)
    return None if len(statements) > 1 else (normalized(statements[0]) if statements else "")


def is_logging_call(statement: Node, scope: HandlerScope) -> bool:
    expressions = statement.named_children if statement.type == EXPRESSION_STATEMENT else [statement]
    if len(expressions) != 1 or expressions[0].type not in CALL_KINDS:
        return False
    function = expressions[0].child_by_field_name("function")
    return function is not None and compact_text(function) in scope.logging_callees


def returned_values(defaults: frozenset[str]) -> frozenset[str]:
    return frozenset(d.removeprefix(RETURN_KEYWORD) for d in defaults if d.startswith(RETURN_KEYWORD))


def logged_default(body: Node, defaults: frozenset[str], scope: HandlerScope) -> str | None:
    *logs, last = statements_of(body) or [body]
    if not logs or not all(is_logging_call(log, scope) for log in logs):
        return None
    result = normalized(last)
    returned = result.removeprefix(RETURN_KEYWORD)
    is_default = result in defaults or (returned != result and returned in scope.default_constants)
    return result if is_default else None


def asserts_failure(clause: Node, names: frozenset[str]) -> bool:
    attempt = clause.parent
    bodies = [] if attempt is None else [child for child in attempt.named_children if child.type == "block"]
    statements = statements_of(bodies[0]) if bodies else []
    last = statements[-1] if statements else None
    call = last.named_children[0] if last is not None and last.type == EXPRESSION_STATEMENT else last
    is_fail = call is not None and call.type in CALL_KINDS and normalized(call).split("(", 1)[0] in FAILING_ASSERTIONS
    return is_fail and not (names & ASSERTION_CATCHERS)
