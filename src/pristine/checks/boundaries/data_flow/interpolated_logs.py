import re
from collections.abc import Callable

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.nodes import COMMENT_KINDS
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_strings import built_string

CHECK_ID = "SAFE-9"
PYTHON_FORMAT_OPS = ("{", "%", "format", "+")
LOGGER = re.compile(r"(.+\.)?_?(logger|log|LOGGER|LOG)|logging")
SCRIPT_LOGGER = re.compile(r"console|(.+\.)?_?(logger|log|LOGGER|LOG)")
LOG_METHODS = frozenset(["debug", "info", "warning", "warn", "error", "exception", "critical", "log"])
NON_MESSAGE_KINDS = COMMENT_KINDS | {"keyword_argument"}


def _may_interpolate_log(parsed: ParsedFile) -> bool:
    text = parsed.text
    if parsed.language == "python":
        return ("log" in text or "LOG" in text) and any(op in text for op in PYTHON_FORMAT_OPS)
    return (
        parsed.language in SCRIPT_LANGUAGES
        and ("log" in text or "LOG" in text or "console" in text)
        and ("${" in text or "+" in text)
    )


def python_message_builder(call: Node, read_text: Callable[[Node | None], str | None] = node_text) -> str | None:
    function = call.child_by_field_name("function")
    if function is None or function.type != "attribute":
        return None
    method = read_text(function.child_by_field_name("attribute")) or ""
    if method not in LOG_METHODS or not LOGGER.fullmatch(read_text(function.child_by_field_name("object")) or ""):
        return None
    arguments = call.child_by_field_name("arguments")
    positional = (
        [] if arguments is None else [arg for arg in arguments.named_children if arg.type not in NON_MESSAGE_KINDS]
    )
    position = int(method == "log")
    built = built_string(positional[position]) if len(positional) > position else None
    return None if built is None else built.method


def script_message_builder(call: Node, read_text: Callable[[Node | None], str | None] = node_text) -> str | None:
    function = call.child_by_field_name("function")
    if function is None or function.type != "member_expression":
        return None
    method = read_text(function.child_by_field_name("property")) or ""
    if method not in LOG_METHODS or not SCRIPT_LOGGER.fullmatch(
        read_text(function.child_by_field_name("object")) or ""
    ):
        return None
    arguments = call.child_by_field_name("arguments")
    message = (
        None
        if arguments is None
        else next((arg for arg in arguments.named_children if arg.type not in COMMENT_KINDS), None)
    )
    if message is None:
        return None
    if message.type == "template_string" and any(
        child.type == "template_substitution" for child in message.named_children
    ):
        return "template interpolation"
    if message.type == "binary_expression" and node_text(message.child_by_field_name("operator")) == "+":
        operands = (message.child_by_field_name("left"), message.child_by_field_name("right"))
        return (
            "string concatenation"
            if any(op is not None and op.type in {"string", "template_string"} for op in operands)
            else None
        )
    return None


def check_interpolated_logs(parsed: ParsedFile) -> list[Finding]:
    if parsed.language == "python":
        builder_for, call_kind = python_message_builder, "call"
    elif parsed.language in SCRIPT_LANGUAGES:
        builder_for, call_kind = script_message_builder, "call_expression"
    else:
        return []
    read_text = parsed.text_of
    return [
        Finding(
            parsed.path,
            line_of(node),
            CHECK_ID,
            Severity.WARNING,
            f"log message is built with {builder}; log a constant message and pass the values as arguments "
            "or structured fields, keeping personal data out",
        )
        for node in parsed.nodes_of(call_kind)
        if (builder := builder_for(node, read_text)) is not None
    ]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Constant Log Messages",
    summary=(
        "Python logging calls whose message is built by an f-string, %-formatting, str.format, or string "
        "concatenation, on logger, log, and logging."
        " JS/TS console, logger and log messages built with template interpolation or literal-string concatenation; "
        "constant messages, format placeholders and structured fields are exempt."
    ),
    run=requiring(_may_interpolate_log, check_interpolated_logs),
)
