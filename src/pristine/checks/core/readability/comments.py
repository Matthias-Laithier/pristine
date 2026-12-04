import re

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import CommentText, ParsedFile, is_docstring, line_of, node_text

CHECK_ID = "STR-4"
PYTHON = "python"
PREVIEW_LENGTH = 60
DOC_TEXT_HINT = "allowed only on units a framework or published reference generator reads (STR-4 exceptions)"
SCRIPT_METADATA_MARKER = "# /// "
SCRIPT_METADATA = re.compile(r"(?m)^# /// (?P<type>[a-zA-Z0-9-]+)$\s(?P<content>(^#(| .*)$\s)+)^# ///$")
COMMENT_MARKERS = re.compile(r"^\s*(#+|//+!?|/\*+!?|--+|;+|%+)?\s*")
DIRECTIVE_PATTERN = re.compile(
    r"noqa\b|pristine\s*:\s*ignore\b|type:\s|fmt:\s*(off|on|skip)\b|pragma\b|(-\*-\s*)?(en)?coding[:=]"
    r"|(pyright|mypy|ty|pyrefly|pylint|ruff|flake8|isort|jshint|jscs)\s*:"
    r"|(eslint|stylelint|oxlint)-(disable|enable)|@ts-(ignore|expect-error|nocheck|check)\b"
    r"|(prettier|biome|deno-lint|dprint)-ignore|(istanbul|c8|v8)\s+ignore\b|<reference\s"
    r"|@(jsx|jsxImportSource|vitest-environment|jest-environment)\b|SPDX-License-Identifier:",
    re.IGNORECASE,
)
CHECKED_JAVASCRIPT_SUFFIXES = (".js", ".mjs", ".cjs")
JSDOC_DECORATION = re.compile(r"^\s*(/\*\*|\*/|\*)?|\*/\s*$")
TYPE = r"\{.+\}"
NAME = r"\[?[\w$.]+(=[^\]]*)?\]?"
TYPE_TAG = re.compile(
    rf"@(type|satisfies)\s*{TYPE}|@(param|property)\s*{TYPE}\s*{NAME}|@returns?\s*{TYPE}"
    rf"|@typedef\s*({TYPE}\s*)?[\w$]+|@template\s+({TYPE}\s+)?[\w$]+(\s*,\s*[\w$]+)*"
)
FRAMEWORK_DECORATOR_NAMES = frozenset(
    {"tool", "tool_plain", "function_tool", "resource", "prompt", "command", "group"}
    | {"get", "post", "put", "patch", "delete", "api_route"}
)
NON_READING_FIELDS = {"attribute": "attribute", "keyword_argument": "name", "assignment": "left"}


def _decorator_name(expression: Node | None) -> str | None:
    if expression is not None and expression.type == "attribute":
        expression = expression.child_by_field_name("attribute")
    return node_text(expression)


def _publishes_docstring(decorator: Node) -> bool:
    expr = decorator.named_children[0] if decorator.named_children else None
    if expr is None or expr.type != "call":
        return _decorator_name(expr) in FRAMEWORK_DECORATOR_NAMES
    if _decorator_name(expr.child_by_field_name("function")) not in FRAMEWORK_DECORATOR_NAMES:
        return False
    args = expr.child_by_field_name("arguments")
    return args is None or not any(
        k.type == "keyword_argument" and node_text(k.child_by_field_name("name")) == "description"
        for k in args.named_children
    )


def _framework_docstring_line(decorated: Node) -> int | None:
    defn = decorated.child_by_field_name("definition")
    body = None if defn is None or defn.type != "function_definition" else defn.child_by_field_name("body")
    if body is None or not body.named_children:
        return None
    if any(_publishes_docstring(child) for child in decorated.named_children if child.type == "decorator"):
        return line_of(body.named_children[0])
    return None


def _is_doc_read(node: Node) -> bool:
    parent = node.parent
    field = None if parent is None else NON_READING_FIELDS.get(parent.type)
    blocked = parent is not None and field is not None and parent.child_by_field_name(field) == node
    return node.type == "identifier" and node_text(node) == "__doc__" and not blocked


def machine_read_docstring_lines(parsed: ParsedFile) -> set[int]:
    if parsed.language != PYTHON:
        return set()
    lines = {
        line
        for node in parsed.nodes_of("decorated_definition")
        if (line := _framework_docstring_line(node)) is not None
    }
    first = parsed.root.named_children[:1]
    if (
        "__doc__" in parsed.text
        and first
        and is_docstring(first[0])
        and any(map(_is_doc_read, parsed.nodes_of("identifier")))
    ):
        lines.add(line_of(first[0]))
    return lines


def is_machine_read(path: str, comment: CommentText) -> bool:
    if (comment.line == 1 and comment.text.startswith("#!")) or DIRECTIVE_PATTERN.match(
        COMMENT_MARKERS.sub("", comment.text, count=1)
    ):
        return True
    if not path.endswith(CHECKED_JAVASCRIPT_SUFFIXES) or not comment.text.startswith("/**"):
        return False
    tags = [tag for line in comment.text.splitlines() if (tag := JSDOC_DECORATION.sub("", line).strip())]
    return bool(tags) and all(TYPE_TAG.fullmatch(tag) for tag in tags)


def script_metadata_lines(parsed: ParsedFile) -> set[int]:
    if parsed.language != PYTHON:
        return set()
    text = parsed.text.replace("\r\n", "\n")
    exempt_lines: set[int] = set()
    comment_lines = {comment.line for comment in parsed.comments if not comment.is_documentation}
    line, position = 1, 0
    while position < len(text) and (match := SCRIPT_METADATA.search(text, position)) is not None:
        line += text.count("\n", position, match.start())
        block_newlines = text.count("\n", match.start(), match.end())
        block = set(range(line, line + block_newlines + 1))
        if match.group("type") == "script" and block <= comment_lines:
            exempt_lines |= block
        line += block_newlines
        position = match.end()
    return exempt_lines


def comment_finding(path: str, comment: CommentText) -> Finding:
    shown = " ".join(comment.text.split())[:PREVIEW_LENGTH]
    message = (
        f"documentation text '{shown}' is {DOC_TEXT_HINT}"
        if comment.is_documentation
        else f"comment '{shown}'; make the code say it, then delete the comment"
    )
    return Finding(path, comment.line, CHECK_ID, Severity.ERROR, message)


def check_comments(parsed: ParsedFile) -> list[Finding]:
    if not parsed.comments:
        return []
    docstring_lines = (
        machine_read_docstring_lines(parsed) if any(c.is_documentation for c in parsed.comments) else set[int]()
    )
    metadata_lines = script_metadata_lines(parsed) if SCRIPT_METADATA_MARKER in parsed.text else set[int]()
    return [
        comment_finding(parsed.path, comment)
        for comment in parsed.comments
        if not is_machine_read(parsed.path, comment)
        and comment.line not in metadata_lines
        and not (comment.is_documentation and comment.line in docstring_lines)
    ]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="No Comments Except Machine-Read Text",
    summary=(
        "Every comment, doc comment, and docstring. Shebangs and comments that start with a toolchain directive, "
        "such as noqa, type: ignore, or eslint-disable, are allowed, and so are Python docstrings "
        "of functions under a framework decorator that publishes them, such as an MCP tool or a FastAPI route, "
        "module docstrings the module reads through __doc__, PEP 723 script metadata blocks, and JSDoc blocks "
        "of only type tags in JavaScript."
    ),
    run=check_comments,
)
