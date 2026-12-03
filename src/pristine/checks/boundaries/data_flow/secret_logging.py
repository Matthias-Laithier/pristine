from collections.abc import Callable, Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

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
BASE_SECRET_WORDS = (
    "password",
    "passwd",
    "secret",
    "api_key",
    "access_token",
    "refresh_token",
    "auth_token",
    "id_token",
    "private_key",
    "client_secret",
    "bearer_token",
    "signing_secret",
    "webhook_secret",
    "authorization",
)
SECRET_WORDS = frozenset({*BASE_SECRET_WORDS, *(word.replace("_", "") for word in BASE_SECRET_WORDS)})
CAMEL_SECRET_SUFFIXES = tuple("".join(part.capitalize() for part in word.split("_")) for word in BASE_SECRET_WORDS)
SAFE_SNAKE_PREFIXES = ("has_", "is_", "redact_", "mask_", "sanitize_", "scrub_", "hash_")
SAFE_CAMEL_PREFIXES = ("has", "is", "redact", "mask", "sanitize", "scrub", "hash")
SAFE_WRAPPERS = frozenset({"len", "bool", "type"})
ENV_DUMP_METHODS = frozenset({"copy", "items", "values", "toString", "valueOf"})
REQUIRED_TEXT = {
    "python": ("logger", "logging", "log.", "print("),
    **dict.fromkeys(SCRIPT_LANGUAGES, ("console.", "logger.", "log.")),
}
LOG_FIX = "redact or omit credentials and environment maps before logging"


def _has_safe_prefix(name: str) -> bool:
    lowered = name.lower()
    if lowered.startswith(SAFE_SNAKE_PREFIXES):
        return True
    return any(
        name.startswith(prefix) and len(name) > len(prefix) and name[len(prefix)].isupper()
        for prefix in SAFE_CAMEL_PREFIXES
    )


def _is_secret_identifier(name: str) -> bool:
    if not name or _has_safe_prefix(name):
        return False
    lowered = name.lower()
    if lowered in SECRET_WORDS or any(lowered.endswith(f"_{word}") for word in SECRET_WORDS):
        return True
    return name.endswith(CAMEL_SECRET_SUFFIXES)


def _is_safe_call(node: Node) -> bool:
    if node.type not in {"call", "call_expression"}:
        return False
    tail = callee_of(node).rsplit(".", 1)[-1]
    return tail in SAFE_WRAPPERS or _has_safe_prefix(tail)


def _iter_arg_values(arguments: Node) -> Iterator[Node]:
    pending = list(reversed(arguments.named_children))
    while pending:
        current = pending.pop()
        if _is_safe_call(current):
            continue
        if current.type in {"keyword_argument", "pair"}:
            value = current.child_by_field_name("value")
            pending.extend([] if value is None else [value])
            continue
        yield current
        pending.extend(reversed(current.named_children))


def _python_log_callee(callee: str) -> bool:
    if callee == "print":
        return True
    receiver, sep, method = callee.rpartition(".")
    return bool(sep) and receiver.rsplit(".", 1)[-1] in PYTHON_LOG_RECEIVERS and method in PYTHON_LOG_METHODS


def _script_log_callee(callee: str) -> bool:
    receiver, sep, method = callee.rpartition(".")
    return bool(sep) and receiver.rsplit(".", 1)[-1] in SCRIPT_LOG_RECEIVERS and method in SCRIPT_LOG_METHODS


def _is_env_dump(node: Node, env_name: str, member_kind: str, subscript_kind: str, field_name: str) -> bool:
    if node_text(node) != env_name:
        return False
    parent = node.parent
    if parent is None or parent.type not in {member_kind, subscript_kind}:
        return True
    if parent.type == member_kind:
        prop = node_text(parent.child_by_field_name(field_name)) or ""
        return prop in ENV_DUMP_METHODS
    return False


def _python_node_secret(node: Node) -> str | None:
    if node.type == "attribute":
        if _is_env_dump(node, "os.environ", "attribute", "subscript", "attribute"):
            return "os.environ"
        attr = node_text(node.child_by_field_name("attribute")) or ""
        return (node_text(node) or attr) if _is_secret_identifier(attr) else None
    if node.type == "identifier":
        parent = node.parent
        is_attr_name = (
            parent is not None and parent.type == "attribute" and parent.child_by_field_name("attribute") == node
        )
        if not is_attr_name:
            name = node_text(node) or ""
            return name if _is_secret_identifier(name) else None
    return None


def _script_node_secret(node: Node) -> str | None:
    if node.type == "member_expression":
        if _is_env_dump(node, "process.env", "member_expression", "subscript_expression", "property"):
            return "process.env"
        prop = node_text(node.child_by_field_name("property")) or ""
        return (node_text(node) or prop) if _is_secret_identifier(prop) else None
    if node.type == "shorthand_property_identifier":
        name = node_text(node) or ""
        return name if _is_secret_identifier(name) else None
    if node.type == "identifier":
        parent = node.parent
        is_prop = (
            parent is not None and parent.type == "member_expression" and parent.child_by_field_name("property") == node
        )
        if not is_prop:
            name = node_text(node) or ""
            return name if _is_secret_identifier(name) else None
    return None


def _log_findings(
    parsed: ParsedFile, call_kind: str, is_log: Callable[[str], bool], detect: Callable[[Node], str | None]
) -> Iterator[Finding]:
    for call in parsed.nodes_of(call_kind):
        if not is_log(callee_of(call)):
            continue
        args = call.child_by_field_name("arguments")
        leaked = next(
            (found for node in ([] if args is None else _iter_arg_values(args)) if (found := detect(node)) is not None),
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
