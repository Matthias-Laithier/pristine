import re
from collections.abc import Callable, Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.secret_logging.patterns import (
    env_key_secret,
    is_env_dump,
    is_secret_identifier,
    iter_arg_values,
)
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text

CHECK_ID = "SAFE-27"
PYTHON_LOG_RECEIVERS = frozenset({"logger", "log", "logging"})
PYTHON_LOG_METHODS = frozenset({"debug", "info", "warning", "warn", "error", "exception", "critical", "log"})
SCRIPT_LOG_RECEIVERS = frozenset({"console", "logger", "log"})
SCRIPT_LOG_METHODS = frozenset({"log", "info", "warn", "error", "debug"})
PYTHON_LOG_TOKENS = ("logger", "logging", "log", "print")
SCRIPT_LOG_TOKENS = ("console", "logger", "log")
SECRET_HINT = re.compile(
    r"password|passwd|secret|authorization|(?:api|private)_?key|(?:access|refresh|auth|id|bearer)_?token",
    re.IGNORECASE,
)
LOG_FIX = "redact or omit credentials and environment maps before logging"


def _may_log_secret(parsed: ParsedFile) -> bool:
    if parsed.is_test:
        return False
    text = parsed.text
    if parsed.language == "python":
        return any(token in text for token in PYTHON_LOG_TOKENS) and (
            "environ" in text or "getenv" in text or SECRET_HINT.search(text) is not None
        )
    if parsed.language in SCRIPT_LANGUAGES:
        return any(token in text for token in SCRIPT_LOG_TOKENS) and (
            "process.env" in text or SECRET_HINT.search(text) is not None
        )
    return False


def _is_python_log_call(parsed: ParsedFile, call: Node) -> bool:
    fn = call.child_by_field_name("function")
    if fn is None:
        return False
    if fn.type == "identifier":
        return parsed.text_of(fn) == "print"
    if fn.type != "attribute" or parsed.text_of(fn.child_by_field_name("attribute")) not in PYTHON_LOG_METHODS:
        return False
    receiver = parsed.text_of(fn.child_by_field_name("object")) or ""
    return receiver.rsplit(".", 1)[-1].strip() in PYTHON_LOG_RECEIVERS


def _is_script_log_call(parsed: ParsedFile, call: Node) -> bool:
    fn = call.child_by_field_name("function")
    if fn is None or fn.type != "member_expression":
        return False
    if parsed.text_of(fn.child_by_field_name("property")) not in SCRIPT_LOG_METHODS:
        return False
    receiver = parsed.text_of(fn.child_by_field_name("object")) or ""
    return receiver.rsplit(".", 1)[-1].strip() in SCRIPT_LOG_RECEIVERS


def _python_env_secret(node: Node) -> str | None:
    if node.type == "subscript" and node_text(node.child_by_field_name("value")) == "os.environ":
        return env_key_secret(node, node.child_by_field_name("subscript"))
    if node.type == "call" and callee_of(node) in {"os.environ.get", "os.getenv"}:
        args = node.child_by_field_name("arguments")
        first = args.named_children[0] if args is not None and args.named_children else None
        return env_key_secret(node, first)
    return None


def _python_node_secret(node: Node) -> str | None:
    if (env_secret := _python_env_secret(node)) is not None:
        return env_secret
    if node.type == "attribute":
        if is_env_dump(node, "os.environ", "attribute", "subscript", "attribute"):
            return "os.environ"
        attr = node_text(node.child_by_field_name("attribute")) or ""
        return (node_text(node) or attr) if is_secret_identifier(attr) else None
    if node.type == "identifier":
        parent = node.parent
        is_attr = parent is not None and parent.type == "attribute" and parent.child_by_field_name("attribute") == node
        name = "" if is_attr else (node_text(node) or "")
        return name if is_secret_identifier(name) else None
    return None


def _script_node_secret(node: Node) -> str | None:
    if node.type == "subscript_expression" and node_text(node.child_by_field_name("object")) == "process.env":
        return env_key_secret(node, node.child_by_field_name("index"))
    if node.type == "member_expression":
        if is_env_dump(node, "process.env", "member_expression", "subscript_expression", "property"):
            return "process.env"
        prop = node_text(node.child_by_field_name("property")) or ""
        return (node_text(node) or prop) if is_secret_identifier(prop) else None
    if node.type == "shorthand_property_identifier":
        name = node_text(node) or ""
        return name if is_secret_identifier(name) else None
    if node.type == "identifier":
        parent = node.parent
        is_prop = (
            parent is not None and parent.type == "member_expression" and parent.child_by_field_name("property") == node
        )
        name = "" if is_prop else (node_text(node) or "")
        return name if is_secret_identifier(name) else None
    return None


def _log_findings(
    parsed: ParsedFile, call_kind: str, is_log: Callable[[ParsedFile, Node], bool], detect: Callable[[Node], str | None]
) -> Iterator[Finding]:
    for call in parsed.nodes_of(call_kind):
        if not is_log(parsed, call):
            continue
        args = call.child_by_field_name("arguments")
        leaked = next(
            (found for node in (() if args is None else iter_arg_values(args)) if (found := detect(node)) is not None),
            None,
        )
        if leaked is not None:
            yield Finding(
                parsed.path, line_of(call), CHECK_ID, Severity.ERROR, f"logs sensitive value '{leaked}'; {LOG_FIX}"
            )


def check_secret_logging(parsed: ParsedFile) -> list[Finding]:
    if parsed.is_test:
        return []
    if parsed.language == "python":
        return list(_log_findings(parsed, "call", _is_python_log_call, _python_node_secret))
    if parsed.language in SCRIPT_LANGUAGES:
        return list(_log_findings(parsed, "call_expression", _is_script_log_call, _script_node_secret))
    return []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Sensitive Data in Logs",
    summary=(
        "Logging full os.environ / process.env maps or secret-named identifiers, attributes, object properties, "
        "and method calls via Python logging/print or JS/TS console/logger. Redaction/boolean/len helpers and tests are exempt."
    ),
    run=requiring(_may_log_secret, check_secret_logging),
)
