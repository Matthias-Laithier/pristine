import re
from operator import itemgetter

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax.nodes import COMMENT_KINDS, DOCUMENTATION_PREFIXES, is_first_docstring
from pristine.syntax.parsing import ParsedFile, is_docstring, line_of

CHECK_ID, PYTHON, PREVIEW_LENGTH = "STR-4", "python", 60
PREVIEW_WORD_LIMIT = PREVIEW_LENGTH // 2 + 1
DOC_TEXT_HINT = "allowed only on units a framework or published reference generator reads (STR-4 exceptions)"
SCRIPT_METADATA_MARKER = "# /// "
SCRIPT_METADATA = re.compile(r"(?m)^# /// (?P<type>[a-zA-Z0-9-]+)$\s(?P<content>(^#(| .*)$\s)+)^# ///$")
DIRECTIVE_COMMENT_PATTERN = re.compile(
    r"^\s*+(?>(?:#+|//+!?|/\*+!?|--+|;+|%+)?)?\s*+(?:"
    r"noqa\b|pristine\s*:\s*ignore\b|type:\s|fmt:\s*(off|on|skip)\b|pragma\b|(-\*-\s*)?(en)?coding[:=]"
    r"|(pyright|mypy|ty|pyrefly|pylint|ruff|flake8|isort|jshint|jscs)\s*:"
    r"|(eslint|stylelint|oxlint)-(disable|enable)|@ts-(ignore|expect-error|nocheck|check)\b"
    r"|(prettier|biome|deno-lint|dprint)-ignore|(istanbul|c8|v8)\s+ignore\b|<reference\s"
    r"|@(jsx|jsxImportSource|vitest-environment|jest-environment)\b|SPDX-License-Identifier:"
    r")",
    re.IGNORECASE,
)
CHECKED_JAVASCRIPT_SUFFIXES = (".js", ".mjs", ".cjs")
JSDOC_DECORATION = re.compile(r"^\s*(/\*\*|\*/|\*)?|\*/\s*$")
TYPE, NAME = r"\{.+\}", r"\[?[\w$.]+(=[^\]]*)?\]?"
TYPE_TAG = re.compile(
    rf"@(type|satisfies)\s*{TYPE}|@(param|property)\s*{TYPE}\s*{NAME}|@returns?\s*{TYPE}"
    rf"|@typedef\s*({TYPE}\s*)?[\w$]+|@template\s+({TYPE}\s+)?[\w$]+(\s*,\s*[\w$]+)*"
)
FRAMEWORK_DECORATOR_NAMES = frozenset(
    {"tool", "tool_plain", "function_tool", "resource", "prompt", "command", "group"}
    | {"get", "post", "put", "patch", "delete", "api_route"}
)
NON_READING_FIELDS = {"attribute": "attribute", "keyword_argument": "name", "assignment": "left"}
QUOTE_CHARS, STRING_PREFIXES = frozenset({'"', "'"}), frozenset("rRuUbBfF")


def _publishes_docstring(parsed: ParsedFile, decorator: Node) -> bool:
    expr = decorator.named_child(0) if decorator.named_child_count else None
    target = expr.child_by_field_name("function") if expr is not None and expr.type == "call" else expr
    name_node = target.child_by_field_name("attribute") if target is not None and target.type == "attribute" else target
    if parsed.text_of(name_node) not in FRAMEWORK_DECORATOR_NAMES:
        return False
    if expr is None or expr.type != "call" or (args := expr.child_by_field_name("arguments")) is None:
        return True
    return not any(
        k.type == "keyword_argument" and parsed.text_of(k.child_by_field_name("name")) == "description"
        for k in args.named_children
    )


def _framework_docstring_line(parsed: ParsedFile, decorated: Node) -> int | None:
    defn = decorated.child_by_field_name("definition")
    body = None if defn is None or defn.type != "function_definition" else defn.child_by_field_name("body")
    if body is None or not body.named_child_count:
        return None
    pub = any(_publishes_docstring(parsed, c) for c in decorated.named_children if c.type == "decorator")
    first = body.named_child(0) if pub else None
    return None if first is None else line_of(first)


def _is_doc_read(parsed: ParsedFile, node: Node) -> bool:
    if parsed.text_of(node) != "__doc__" or (parent := node.parent) is None:
        return False
    field = NON_READING_FIELDS.get(parent.type)
    return field is None or parent.child_by_field_name(field) != node


def machine_read_docstring_lines(parsed: ParsedFile) -> set[int]:
    by_type = parsed.nodes_by_type
    lines = {
        line
        for node in by_type.get("decorated_definition", ())
        if (line := _framework_docstring_line(parsed, node)) is not None
    }
    first = parsed.root.named_child(0) if parsed.root.named_child_count else None
    if (
        "__doc__" in parsed.text
        and first is not None
        and is_docstring(first)
        and any(_is_doc_read(parsed, node) for node in by_type.get("identifier", ()))
    ):
        lines.add(line_of(first))
    return lines


def _script_metadata_lines(parsed: ParsedFile, comment_lines: set[int]) -> set[int]:
    text, exempt, line, pos = parsed.text.replace("\r\n", "\n"), set[int](), 1, 0
    while pos < len(text) and (m := SCRIPT_METADATA.search(text, pos)) is not None:
        line += text.count("\n", pos, m.start())
        newlines = text.count("\n", m.start(), m.end())
        block = set(range(line, line + newlines + 1))
        if m.group("type") == "script" and block <= comment_lines:
            exempt |= block
        line, pos = line + newlines, m.end()
    return exempt


def _starts_with_string(text: str, pos: int, length: int) -> bool:
    if (ch := text[pos]) in QUOTE_CHARS:
        return True
    if ch not in STRING_PREFIXES or pos + 1 >= length:
        return False
    c1 = text[pos + 1]
    return c1 in QUOTE_CHARS or (c1 in STRING_PREFIXES and pos + 2 < length and text[pos + 2] in QUOTE_CHARS)


def _python_docstrings(parsed: ParsedFile) -> list[Node]:
    by_type = parsed.nodes_by_type
    if "docstring" not in by_type:
        return []
    root_first = parsed.root.named_child(0) if parsed.root.named_child_count else None
    docs = [root_first] if root_first is not None and is_first_docstring(root_first) else []
    text, is_ascii, length = parsed.text, parsed.is_ascii, len(parsed.text)
    docs.extend(
        first
        for block in by_type.get("block", ())
        if (not is_ascii or _starts_with_string(text, block.start_byte, length))
        and block.named_child_count
        and (first := block.named_child(0)) is not None
        and is_first_docstring(first)
    )
    return docs


def _is_jsdoc_type_only(text: str) -> bool:
    tags = [tag for raw_line in text.splitlines() if (tag := JSDOC_DECORATION.sub("", raw_line).strip())]
    return bool(tags) and all(TYPE_TAG.fullmatch(tag) for tag in tags)


def _build_findings(
    path: str, entries: list[tuple[int, str, bool]], *, is_checked_js: bool, skip_lines: set[int], doc_lines: set[int]
) -> list[Finding]:
    match_directive, findings = DIRECTIVE_COMMENT_PATTERN.match, list[Finding]()
    for line, text, is_doc in entries:
        if (line == 1 and text.startswith("#!")) or match_directive(text):
            continue
        if line in skip_lines or (is_doc and line in doc_lines):
            continue
        if is_checked_js and text.startswith("/**") and _is_jsdoc_type_only(text):
            continue
        simple = "\n" not in text and "\t" not in text and "\r" not in text and "  " not in text
        shown = text.strip() if simple else " ".join(text.split(None, PREVIEW_WORD_LIMIT)[:PREVIEW_WORD_LIMIT])
        shown = shown[:PREVIEW_LENGTH]
        msg = (
            f"documentation text '{shown}' is {DOC_TEXT_HINT}"
            if is_doc
            else f"comment '{shown}'; make the code say it, then delete the comment"
        )
        findings.append(Finding(path, line, CHECK_ID, Severity.ERROR, msg))
    return findings


def check_comments(parsed: ParsedFile) -> list[Finding]:
    by_type, is_python = parsed.nodes_by_type, parsed.language == PYTHON
    groups = [found for kind in COMMENT_KINDS if (found := by_type.get(kind)) is not None]
    docstrings = _python_docstrings(parsed) if is_python else []
    if not groups and not docstrings:
        return []
    full_text, is_ascii = parsed.text, parsed.is_ascii
    has_meta = is_python and SCRIPT_METADATA_MARKER in full_text
    comment_nodes = groups[0] if len(groups) == 1 else [node for group in groups for node in group]
    entries, non_doc_lines = list[tuple[int, str, bool]](), set[int]()
    for node in comment_nodes:
        line = node.start_point.row + 1
        text = full_text[node.start_byte : node.end_byte] if is_ascii else (parsed.text_of(node) or "")
        is_doc = (text.lstrip() if text and text[0] <= " " else text).startswith(DOCUMENTATION_PREFIXES)
        if has_meta and not is_doc:
            non_doc_lines.add(line)
        entries.append((line, text, is_doc))
    entries.extend(
        (n.start_point.row + 1, full_text[n.start_byte : n.end_byte] if is_ascii else (parsed.text_of(n) or ""), True)
        for n in docstrings
    )
    if len(groups) > 1 or (groups and docstrings):
        entries.sort(key=itemgetter(0))
    return _build_findings(
        parsed.path,
        entries,
        is_checked_js=parsed.path.endswith(CHECKED_JAVASCRIPT_SUFFIXES),
        skip_lines=_script_metadata_lines(parsed, non_doc_lines) if has_meta else set(),
        doc_lines=machine_read_docstring_lines(parsed) if docstrings else set(),
    )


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
