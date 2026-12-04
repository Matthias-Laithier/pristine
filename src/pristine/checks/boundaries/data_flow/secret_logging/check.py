import re
from collections.abc import Callable, Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.secret_logging.patterns import (
    env_key_secret,
    fast_callee,
    is_env_dump,
    is_secret_identifier,
    iter_arg_values,
)
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "SAFE-27"
PYTHON_LOG_RECEIVERS = frozenset({"logger", "log", "logging"})
PYTHON_LOG_METHODS = frozenset({"debug", "info", "warning", "warn", "error", "exception", "critical", "log"})
SCRIPT_LOG_RECEIVERS = frozenset({"console", "logger", "log"})
SCRIPT_LOG_METHODS = frozenset({"log", "info", "warn", "error", "debug"})
SECRET_HINT = re.compile(
    r"password|passwd|secret|authorization|(?:api|private)_?key|(?:access|refresh|auth|id|bearer)_?token",
    re.IGNORECASE,
)
LOG_FIX = "redact or omit credentials and environment maps before logging"


def _may_have_log_call(parsed: ParsedFile) -> bool:
    if parsed.is_test:
        return False
    text = parsed.text
    if parsed.language == "python":
        return bool(parsed.nodes_by_type.get("call")) and (
            "logger" in text or "logging" in text or "print" in text or "log" in text
        )
    if parsed.language in SCRIPT_LANGUAGES:
        return bool(parsed.nodes_by_type.get("call_expression")) and (
            "console" in text or "logger" in text or "log" in text
        )
    return False


def _python_args_hint(text: str) -> bool:
    return "environ" in text or "getenv" in text or SECRET_HINT.search(text) is not None


def _script_args_hint(text: str) -> bool:
    return "process.env" in text or SECRET_HINT.search(text) is not None


def _is_python_log_call(parsed: ParsedFile, call: Node) -> bool:
    fn = call.child_by_field_name("function")
    if fn is None:
        return False
    if fn.type == "identifier":
        return parsed.text_of(fn) == "print"
    if fn.type != "attribute" or "log" not in (parsed.text_of(fn) or ""):
        return False
    if parsed.text_of(fn.child_by_field_name("attribute")) not in PYTHON_LOG_METHODS:
        return False
    receiver = parsed.text_of(fn.child_by_field_name("object")) or ""
    return receiver.rsplit(".", 1)[-1].strip() in PYTHON_LOG_RECEIVERS


def _is_script_log_call(parsed: ParsedFile, call: Node) -> bool:
    fn = call.child_by_field_name("function")
    if fn is None or fn.type != "member_expression":
        return False
    raw = parsed.text_of(fn) or ""
    if "console" not in raw and "log" not in raw:
        return False
    if parsed.text_of(fn.child_by_field_name("property")) not in SCRIPT_LOG_METHODS:
        return False
    receiver = parsed.text_of(fn.child_by_field_name("object")) or ""
    return receiver.rsplit(".", 1)[-1].strip() in SCRIPT_LOG_RECEIVERS


def _python_env_secret(parsed: ParsedFile, node: Node) -> str | None:
    if node.type == "subscript" and parsed.text_of(node.child_by_field_name("value")) == "os.environ":
        return env_key_secret(parsed, node, node.child_by_field_name("subscript"))
    if node.type == "call" and fast_callee(parsed, node) in {"os.environ.get", "os.getenv"}:
        args = node.child_by_field_name("arguments")
        first = args.named_children[0] if args is not None and args.named_children else None
        return env_key_secret(parsed, node, first)
    return None


def _python_node_secret(parsed: ParsedFile, node: Node) -> str | None:
    if (env_secret := _python_env_secret(parsed, node)) is not None:
        return env_secret
    if node.type == "attribute":
        if is_env_dump(parsed, node, "os.environ", "attribute", "subscript", "attribute"):
            return "os.environ"
        attr = parsed.text_of(node.child_by_field_name("attribute")) or ""
        return (parsed.text_of(node) or attr) if is_secret_identifier(attr) else None
    if node.type == "identifier":
        parent = node.parent
        is_attr = parent is not None and parent.type == "attribute" and parent.child_by_field_name("attribute") == node
        name = "" if is_attr else (parsed.text_of(node) or "")
        return name if is_secret_identifier(name) else None
    return None


def _script_node_secret(parsed: ParsedFile, node: Node) -> str | None:
    if node.type == "subscript_expression" and parsed.text_of(node.child_by_field_name("object")) == "process.env":
        return env_key_secret(parsed, node, node.child_by_field_name("index"))
    if node.type == "member_expression":
        if is_env_dump(parsed, node, "process.env", "member_expression", "subscript_expression", "property"):
            return "process.env"
        prop = parsed.text_of(node.child_by_field_name("property")) or ""
        return (parsed.text_of(node) or prop) if is_secret_identifier(prop) else None
    if node.type == "shorthand_property_identifier":
        name = parsed.text_of(node) or ""
        return name if is_secret_identifier(name) else None
    if node.type == "identifier":
        parent = node.parent
        is_prop = (
            parent is not None and parent.type == "member_expression" and parent.child_by_field_name("property") == node
        )
        name = "" if is_prop else (parsed.text_of(node) or "")
        return name if is_secret_identifier(name) else None
    return None


def _log_findings(
    parsed: ParsedFile,
    call_kind: str,
    is_log: Callable[[ParsedFile, Node], bool],
    hint: Callable[[str], bool],
    detect: Callable[[ParsedFile, Node], str | None],
) -> Iterator[Finding]:
    for call in parsed.nodes_of(call_kind):
        if not is_log(parsed, call):
            continue
        args = call.child_by_field_name("arguments")
        if args is None or not args.named_child_count or not hint(parsed.text_of(args) or ""):
            continue
        leaked = next(
            (found for node in iter_arg_values(parsed, args) if (found := detect(parsed, node)) is not None), None
        )
        if leaked is not None:
            yield Finding(
                parsed.path, line_of(call), CHECK_ID, Severity.ERROR, f"logs sensitive value '{leaked}'; {LOG_FIX}"
            )


def check_secret_logging(parsed: ParsedFile) -> list[Finding]:
    if parsed.is_test:
        return []
    if parsed.language == "python":
        return list(_log_findings(parsed, "call", _is_python_log_call, _python_args_hint, _python_node_secret))
    if parsed.language in SCRIPT_LANGUAGES:
        return list(
            _log_findings(parsed, "call_expression", _is_script_log_call, _script_args_hint, _script_node_secret)
        )
    return []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Sensitive Data in Logs",
    summary=(
        "Logging full os.environ / process.env maps or secret-named identifiers, attributes, object properties, "
        "and method calls via Python logging/print or JS/TS console/logger. Redaction/boolean/len helpers and tests are exempt."
    ),
    run=requiring(_may_have_log_call, check_secret_logging),
)
