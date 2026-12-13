lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Limit, Severity
from pristine.syntax.nodes import FUNCTION_KINDS, ParsedFile
from pristine.syntax.parsing import node_text

CHECK_ID = "STR-2"
FUNCTION_LINE_LIMIT = Limit(target=30, hard=50)
SINGLE_CLAUSE_KINDS = frozenset({"return_statement", "raise_statement", "expression_statement", "pass_statement"})


def is_single_clause(case: Node) -> bool:
    consequence = case.child_by_field_name("consequence")
    return (
        consequence is not None
        and consequence.named_child_count == 1
        and consequence.named_children[0].type in SINGLE_CLAUSE_KINDS
        and consequence.named_children[0].start_point.row == consequence.named_children[0].end_point.row
    )


def is_exhaustive_match_function(node: Node) -> bool:
    body = node.child_by_field_name("body")
    if body is None or body.named_child_count != 1 or body.named_children[0].type != "match_statement":
        return False
    match_body = body.named_children[0].child_by_field_name("body")
    cases = [] if match_body is None else match_body.named_children
    if not cases or any(case.type != "case_clause" or not is_single_clause(case) for case in cases):
        return False
    final_case = cases[-1]
    patterns = [child for child in final_case.named_children if child.type == "case_pattern"]
    if final_case.child_by_field_name("guard") is not None or len(patterns) != 1:
        return False
    pattern = patterns[0]
    return node_text(pattern) == "_" or (
        pattern.named_child_count == 1
        and pattern.named_children[0].type == "dotted_name"
        and pattern.named_children[0].named_child_count == 1
        and pattern.named_children[0].named_children[0].type == "identifier"
    )


def _non_blank(lines: tuple[str, ...], start_row: int, end_row: int) -> int:
    return sum(map(bool, map(str.strip, lines[start_row : end_row + 1])))


def _function_name(parsed: ParsedFile, node: Node) -> str:
    return (
        parsed.text_of(node.child_by_field_name("name"))
        or (None if node.parent is None else parsed.text_of(node.parent.child_by_field_name("name")))
        or "<anonymous>"
    )


def _oversized_functions(parsed: ParsedFile) -> list[tuple[Node, int, Severity]]:
    target = FUNCTION_LINE_LIMIT.target
    if parsed.text.count("\n") < target:
        return []
    min_bytes = target * 2
    by_type = parsed.nodes_by_type
    lines: tuple[str, ...] | None = None
    oversized: list[tuple[Node, int, Severity]] = []
    for node in (n for kind in FUNCTION_KINDS for n in by_type.get(kind, ())):
        if node.end_byte - node.start_byte < min_bytes:
            continue
        start_row, end_row = node.start_point.row, node.end_point.row
        if end_row - start_row < target:
            continue
        if lines is None:
            lines = parsed.lines
        count = _non_blank(lines, start_row, end_row)
        if (sev := FUNCTION_LINE_LIMIT.severity_for(count)) is not None:
            oversized.append((node, count, sev))
    return oversized


def check_function_size(parsed: ParsedFile) -> list[Finding]:
    oversized = _oversized_functions(parsed)
    if not oversized:
        return []
    if len(oversized) > 1:
        oversized.sort(key=lambda item: (item[0].start_byte, -item[0].end_byte))
    check_match = parsed.language == "python" and "match " in parsed.text
    return [
        Finding(
            parsed.path,
            node.start_point.row + 1,
            CHECK_ID,
            sev,
            f"function '{_function_name(parsed, node)}' has {count} non-blank lines ({FUNCTION_LINE_LIMIT.describe()}); "
            "extract cohesive named helpers — do NOT compress lines, chain statements with ';', or pass 6+ params to mechanical wrappers",
        )
        for node, count, sev in oversized
        if not (check_match and node.type == "function_definition" and is_exhaustive_match_function(node))
    ]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Function Size",
    summary=(
        f"Function and method length, blank lines excluded ({FUNCTION_LINE_LIMIT.describe()}); "
        "exhaustive Python matches with one single-line clause per branch are exempt."
    ),
    run=check_function_size,
)
