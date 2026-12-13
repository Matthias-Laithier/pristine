from dataclasses import dataclass

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.nodes import CALL_KINDS, COMMENT_KINDS
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "SAFE-4"
PROPAGATE_HINT = (
    "handle a specific recoverable case, translate it while keeping the cause, or let it propagate — "
    "do NOT silence it by logging before returning a fallback or listing broad exception tuples"
)
NARROW_HINT = (
    "narrow the catch to the expected error, or let the failure propagate — "
    "do NOT silence it by logging and returning a fallback"
)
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


def compact_of(parsed: ParsedFile, node: Node | None) -> str:
    text = parsed.text_of(node) or ""
    return "".join(text.split()) if (" " in text or "\n" in text or "\t" in text or "\r" in text) else text


def normalized(parsed: ParsedFile, node: Node) -> str:
    return " ".join((parsed.text_of(node) or "").split()).rstrip(";")


def statements_of(body: Node) -> list[Node]:
    return [child for child in body.named_children if child.type not in COMMENT_KINDS]


def body_text(parsed: ParsedFile, statements: list[Node]) -> str | None:
    return None if len(statements) > 1 else (normalized(parsed, statements[0]) if statements else "")


def call_function(statement: Node) -> Node | None:
    expressions = statement.named_children if statement.type == EXPRESSION_STATEMENT else [statement]
    if len(expressions) != 1 or expressions[0].type not in CALL_KINDS:
        return None
    return expressions[0].child_by_field_name("function")


def is_default_return_candidate(parsed: ParsedFile, last: Node, defaults: frozenset[str]) -> str | None:
    if last.type != "return_statement":
        return None
    result = normalized(parsed, last)
    if result in defaults:
        return result
    if last.named_child_count == 1 and last.named_child(0).type == "identifier":
        return result
    return None


def returned_values(defaults: frozenset[str]) -> frozenset[str]:
    return frozenset(d.removeprefix(RETURN_KEYWORD) for d in defaults if d.startswith(RETURN_KEYWORD))


def logged_default(
    parsed: ParsedFile,
    log_fns: list[Node],
    result: str,
    defaults: frozenset[str],
    scope: HandlerScope,
) -> str | None:
    if not all(compact_of(parsed, fn) in scope.logging_callees for fn in log_fns):
        return None
    returned = result.removeprefix(RETURN_KEYWORD)
    is_default = result in defaults or (returned != result and returned in scope.default_constants)
    return result if is_default else None


def asserts_failure(parsed: ParsedFile, clause: Node, names: frozenset[str]) -> bool:
    if names & ASSERTION_CATCHERS:
        return False
    attempt = clause.parent
    bodies = [] if attempt is None else [child for child in attempt.named_children if child.type == "block"]
    statements = statements_of(bodies[0]) if bodies else []
    last = statements[-1] if statements else None
    call = last.named_children[0] if last is not None and last.type == EXPRESSION_STATEMENT else last
    return (
        call is not None and call.type in CALL_KINDS and normalized(parsed, call).split("(", 1)[0] in FAILING_ASSERTIONS
    )
