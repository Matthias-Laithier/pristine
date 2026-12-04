from collections.abc import Callable, Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.secret_logging.patterns import (
    env_key_secret,
    is_env_dump,
    is_secret_identifier,
    iter_arg_values,
)
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text

CHECK_ID = "SAFE-27"
PYTHON_LOG_RECEIVERS = frozenset({"logger", "log", "logging"})
PYTHON_LOG_METHODS = frozenset({"debug", "info", "warning", "warn", "error", "exception", "critical", "log"})
SCRIPT_LOG_RECEIVERS = frozenset({"console", "logger", "log"})
SCRIPT_LOG_METHODS = frozenset({"log", "info", "warn", "error", "debug"})
REQUIRED_TEXT = {
    "python": ("logger", "logging", "log", "print"),
    **dict.fromkeys(SCRIPT_LANGUAGES, ("console", "logger", "log")),
}
LOG_FIX = "redact or omit credentials and environment maps before logging"


def _python_log_callee(callee: str) -> bool:
    receiver, sep, method = callee.rpartition(".")
    return callee == "print" or (
        bool(sep) and receiver.rsplit(".", 1)[-1] in PYTHON_LOG_RECEIVERS and method in PYTHON_LOG_METHODS
    )


def _script_log_callee(callee: str) -> bool:
    receiver, sep, method = callee.rpartition(".")
    return bool(sep) and receiver.rsplit(".", 1)[-1] in SCRIPT_LOG_RECEIVERS and method in SCRIPT_LOG_METHODS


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
    parsed: ParsedFile, call_kind: str, is_log: Callable[[str], bool], detect: Callable[[Node], str | None]
) -> Iterator[Finding]:
    for call in parsed.nodes_of(call_kind):
        if not is_log(callee_of(call)):
            continue
        args = call.child_by_field_name("arguments")
        leaked = next(
            (found for node in ([] if args is None else iter_arg_values(args)) if (found := detect(node)) is not None),
            None,
        )
        if leaked is not None:
            yield Finding(
                parsed.path, line_of(call), CHECK_ID, Severity.ERROR, f"logs sensitive value '{leaked}'; {LOG_FIX}"
            )


def check_secret_logging(parsed: ParsedFile) -> list[Finding]:
    if is_test_path(PurePath(parsed.path)):
        return []
    if parsed.language == "python":
        return list(_log_findings(parsed, "call", _python_log_callee, _python_node_secret))
    if parsed.language in SCRIPT_LANGUAGES:
        return list(_log_findings(parsed, "call_expression", _script_log_callee, _script_node_secret))
    return []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Sensitive Data in Logs",
    summary=(
        "Logging full os.environ / process.env maps or secret-named identifiers, attributes, object properties, "
        "and method calls via Python logging/print or JS/TS console/logger. Redaction/boolean/len helpers and tests are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_secret_logging),
)
