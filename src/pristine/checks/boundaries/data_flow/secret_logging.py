from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of, node_text

CHECK_ID = "SAFE-27"
PYTHON_LOG_RECEIVERS = frozenset({"logger", "log", "logging"})
PYTHON_LOG_METHODS = frozenset({"debug", "info", "warning", "warn", "error", "exception", "critical", "log"})
SCRIPT_LOG_RECEIVERS = frozenset({"console", "logger", "log"})
SCRIPT_LOG_METHODS = frozenset({"log", "info", "warn", "error", "debug"})
SECRET_WORDS = frozenset(
    {
        "password",
        "passwd",
        "secret",
        "api_key",
        "apikey",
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
    }
)
CAMEL_SECRET_SUFFIXES = (
    "Password",
    "Passwd",
    "Secret",
    "ApiKey",
    "AccessToken",
    "RefreshToken",
    "AuthToken",
    "IdToken",
    "PrivateKey",
    "ClientSecret",
    "BearerToken",
    "Authorization",
)
REQUIRED_TEXT = {
    "python": ("logger", "logging", "log.", "print("),
    **dict.fromkeys(SCRIPT_LANGUAGES, ("console.", "logger.", "log.")),
}
LOG_FIX = "redact or omit credentials and environment maps before logging"


def _is_secret_identifier(name: str) -> bool:
    lowered = name.lower()
    if lowered in SECRET_WORDS:
        return True
    if any(lowered.endswith(f"_{word}") for word in SECRET_WORDS):
        return True
    return name.endswith(CAMEL_SECRET_SUFFIXES)


def _python_log_callee(callee: str) -> bool:
    if callee == "print":
        return True
    receiver, sep, method = callee.rpartition(".")
    return bool(sep) and receiver.rsplit(".", 1)[-1] in PYTHON_LOG_RECEIVERS and method in PYTHON_LOG_METHODS


def _script_log_callee(callee: str) -> bool:
    receiver, sep, method = callee.rpartition(".")
    return bool(sep) and receiver.rsplit(".", 1)[-1] in SCRIPT_LOG_RECEIVERS and method in SCRIPT_LOG_METHODS


def _python_node_secret(node: Node) -> str | None:
    if node.type == "attribute":
        if node_text(node) == "os.environ" and (
            node.parent is None or node.parent.type not in {"subscript", "attribute"}
        ):
            return "os.environ"
        attr = node_text(node.child_by_field_name("attribute")) or ""
        return (node_text(node) or attr) if _is_secret_identifier(attr) else None
    if node.type == "identifier" and (node.parent is None or node.parent.type != "attribute"):
        name = node_text(node) or ""
        return name if _is_secret_identifier(name) else None
    return None


def _python_sensitive_expr(arguments: Node) -> str | None:
    return next((found for node in all_nodes(arguments) if (found := _python_node_secret(node)) is not None), None)


def _script_node_secret(node: Node) -> str | None:
    if node.type == "member_expression":
        if node_text(node) == "process.env" and (
            node.parent is None or node.parent.type not in {"member_expression", "subscript_expression"}
        ):
            return "process.env"
        prop = node_text(node.child_by_field_name("property")) or ""
        return (node_text(node) or prop) if _is_secret_identifier(prop) else None
    if node.type == "identifier" and (node.parent is None or node.parent.type not in {"member_expression", "pair"}):
        name = node_text(node) or ""
        return name if _is_secret_identifier(name) else None
    return None


def _script_sensitive_expr(arguments: Node) -> str | None:
    return next((found for node in all_nodes(arguments) if (found := _script_node_secret(node)) is not None), None)


def _python_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for call in parsed.nodes_of("call"):
        if not _python_log_callee(callee_of(call)):
            continue
        args = call.child_by_field_name("arguments")
        leaked = None if args is None else _python_sensitive_expr(args)
        if leaked is not None:
            message = f"logs sensitive value '{leaked}'; {LOG_FIX}"
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message)


def _script_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for call in parsed.nodes_of("call_expression"):
        if not _script_log_callee(callee_of(call)):
            continue
        args = call.child_by_field_name("arguments")
        leaked = None if args is None else _script_sensitive_expr(args)
        if leaked is not None:
            message = f"logs sensitive value '{leaked}'; {LOG_FIX}"
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message)


def check_secret_logging(parsed: ParsedFile) -> list[Finding]:
    if is_test_path(PurePath(parsed.path)):
        return []
    if parsed.language == "python":
        return list(_python_findings(parsed))
    if parsed.language in SCRIPT_LANGUAGES:
        return list(_script_findings(parsed))
    return []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Sensitive Data in Logs",
    summary=(
        "Logging full os.environ / process.env maps or secret-named identifiers and attributes (passwords, tokens, "
        "API keys, private keys, secrets, authorization) via Python logging/print or JS/TS console/logger. Tests are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_secret_logging),
)
