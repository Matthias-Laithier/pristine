from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.core.readability.agent_integrity.python_bodies import body_error
from pristine.checks.core.readability.agent_integrity.python_density import dense_lines
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "STR-25"
SCRIPT_LANGUAGE_SET = frozenset(SCRIPT_LANGUAGES)
MAX_HELPER_PARAMS = 10
MAX_TERNARY_CHAIN_DEPTH = 4
MAX_NESTED_BRANCH_TERNARY_DEPTH = 3
PY_TERNARY_ARITY = 3
SELF_PARAMS = frozenset({"self", "cls"})
PY_PARAM_KINDS = frozenset({"identifier", "typed_parameter", "default_parameter", "typed_default_parameter"})
SEMICOLON_MSG = (
    "multiple statements packed onto one line with ';'; put each statement on its own line and refactor cleanly "
    "instead of compressing code to stay under line limits"
)
TERNARY_MSG = (
    "nested ternary expression; replace with an explicit if/elif/else or lookup table instead of flattening "
    "control flow into code golf"
)
PARAM_SOUP_MSG = (
    "private helper '{}' takes {} parameters; group related inputs into a cohesive type instead of mechanically "
    "slicing a long function into a parameter-soup wrapper"
)
IIFE_MSG = (
    "synchronous inline IIFE inside a function body; extract a named helper or use clear control flow instead of "
    "wrapping blocks to flatten nesting"
)


def _same_line_lines(block: Node, skip_kinds: frozenset[str], reported: set[int]) -> Iterator[int]:
    prev_line = -1
    for child in block.named_children:
        if child.type in skip_kinds:
            continue
        cur_line = child.start_point[0] + 1
        if cur_line == prev_line and cur_line not in reported:
            reported.add(cur_line)
            yield cur_line
        prev_line = cur_line


def _py_packed_statements(parsed: ParsedFile) -> Iterator[Finding]:
    has_semicolon = ";" in parsed.text
    has_ellipsis = "..." in parsed.text
    stub_file = parsed.path.endswith(".pyi")
    reported: set[int] = set()
    skip = frozenset({"comment"})
    for block in parsed.nodes_of("module", "block"):
        if error := body_error(block, has_ellipsis=has_ellipsis, stub_file=stub_file):
            line, message = error
            reported.add(line)
            yield Finding(parsed.path, line, CHECK_ID, Severity.ERROR, message)
        if not has_semicolon:
            continue
        for ln in _same_line_lines(block, skip, reported):
            yield Finding(parsed.path, ln, CHECK_ID, Severity.ERROR, SEMICOLON_MSG)


def _ternary_depth(node: Node, kind: str) -> int:
    depth, cur = 1, node.parent
    while cur is not None:
        if cur.type == kind:
            depth += 1
        elif cur.type != "parenthesized_expression":
            break
        cur = cur.parent
    return depth


def _unwrap_parent(node: Node) -> tuple[Node, Node | None]:
    child, parent = node, node.parent
    while parent is not None and parent.type == "parenthesized_expression":
        child, parent = parent, parent.parent
    return child, parent


def _py_nested_ternaries(parsed: ParsedFile) -> Iterator[Finding]:
    reported: set[int] = set()
    for node in parsed.nodes_of("conditional_expression"):
        child, parent = _unwrap_parent(node)
        if parent is None or parent.type != "conditional_expression" or parent.named_child_count < PY_TERNARY_ARITY:
            continue
        in_non_else = child != parent.named_child(2)
        depth = _ternary_depth(node, "conditional_expression")
        limit = MAX_NESTED_BRANCH_TERNARY_DEPTH if in_non_else else MAX_TERNARY_CHAIN_DEPTH
        if depth >= limit and (ln := line_of(node)) not in reported:
            reported.add(ln)
            yield Finding(parsed.path, ln, CHECK_ID, Severity.WARNING, TERNARY_MSG)


def _py_param_count(fn: Node) -> int:
    params = fn.child_by_field_name("parameters")
    if params is None:
        return 0
    names = [
        ((c.named_child(0) if c.named_child_count else c).text or b"").decode("utf-8", "replace")
        for c in params.named_children
        if c.type in PY_PARAM_KINDS
    ]
    return len(names) - (1 if names and names[0] in SELF_PARAMS else 0)


def _py_param_soup_helpers(parsed: ParsedFile) -> Iterator[Finding]:
    for fn in parsed.nodes_of("function_definition"):
        name = parsed.text_of(fn.child_by_field_name("name")) or ""
        if not name.startswith("_") or name.startswith("__"):
            continue
        count = _py_param_count(fn)
        if count >= MAX_HELPER_PARAMS:
            yield Finding(parsed.path, line_of(fn), CHECK_ID, Severity.WARNING, PARAM_SOUP_MSG.format(name, count))


def _script_packed_statements(parsed: ParsedFile) -> Iterator[Finding]:
    if ";" not in parsed.text:
        return
    reported: set[int] = set()
    skip = frozenset({"comment", "empty_statement"})
    for block in parsed.nodes_of("statement_block", "program"):
        if block.type == "statement_block" and block.start_point[0] == block.end_point[0]:
            continue
        for ln in _same_line_lines(block, skip, reported):
            yield Finding(parsed.path, ln, CHECK_ID, Severity.ERROR, SEMICOLON_MSG)


def _script_nested_ternaries(parsed: ParsedFile) -> Iterator[Finding]:
    reported: set[int] = set()
    for node in parsed.nodes_of("ternary_expression"):
        child, parent = _unwrap_parent(node)
        if parent is None or parent.type != "ternary_expression":
            continue
        in_consequent = parent.child_by_field_name("consequence") == child
        depth = _ternary_depth(node, "ternary_expression")
        limit = MAX_NESTED_BRANCH_TERNARY_DEPTH if in_consequent else MAX_TERNARY_CHAIN_DEPTH
        if depth >= limit and (ln := line_of(node)) not in reported:
            reported.add(ln)
            yield Finding(parsed.path, ln, CHECK_ID, Severity.WARNING, TERNARY_MSG)


def _is_inside_function(node: Node) -> bool:
    cur = node.parent
    while cur is not None:
        if cur.type in {"function_declaration", "method_definition", "arrow_function", "function_expression"}:
            return True
        cur = cur.parent
    return False


def _script_sync_iifes(parsed: ParsedFile) -> Iterator[Finding]:
    for call in parsed.nodes_of("call_expression"):
        fn = call.child_by_field_name("function")
        while fn is not None and fn.type == "parenthesized_expression" and fn.named_child_count == 1:
            fn = fn.named_child(0)
        if fn is None or fn.type not in {"arrow_function", "function_expression"}:
            continue
        text = parsed.text_of(fn) or ""
        if text.lstrip().startswith("async") or not _is_inside_function(call):
            continue
        body = fn.child_by_field_name("body")
        if body is not None and body.type == "statement_block":
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, IIFE_MSG)


def check_code_golf(parsed: ParsedFile) -> list[Finding]:
    if parsed.language == "python":
        return [
            *dense_lines(parsed, CHECK_ID),
            *_py_packed_statements(parsed),
            *_py_nested_ternaries(parsed),
            *_py_param_soup_helpers(parsed),
        ]
    if parsed.language in SCRIPT_LANGUAGE_SET:
        return [*_script_packed_statements(parsed), *_script_nested_ternaries(parsed), *_script_sync_iifes(parsed)]
    return []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Code Golf and Artificial Compression",
    summary=(
        "Python lines over 300 characters or over 20 elements of one collection literal per line. "
        "Multiple statements packed onto "
        "one line with ';', inline Python bodies, and sole ellipsis function bodies (allowed in .pyi), "
        "deeply nested ternaries (depth >= 3 or nested in true/consequent branch), "
        "Python private helpers taking 10+ parameters, and synchronous inline IIFEs inside JS/TS function bodies."
    ),
    run=check_code_golf,
)
