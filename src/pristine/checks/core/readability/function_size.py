lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Limit
from pristine.syntax.nodes import ParsedFile
from pristine.syntax.parsing import line_of, node_text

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


def _non_blank(lines: tuple[str, ...], start: int, end: int) -> int:
    return sum(1 for line in lines[start - 1 : end] if line.strip())


def check_function_size(parsed: ParsedFile) -> list[Finding]:
    lines = parsed.lines
    oversized = [
        (fn, count, sev)
        for fn in parsed.functions
        if (sev := FUNCTION_LINE_LIMIT.severity_for(count := _non_blank(lines, fn.start_line, fn.end_line))) is not None
    ]
    if not oversized:
        return []
    exempt = (
        {line_of(n) for n in parsed.nodes_of("function_definition") if is_exhaustive_match_function(n)}
        if parsed.language == "python" and "match " in parsed.text
        else set[int]()
    )
    return [
        Finding(
            parsed.path,
            fn.start_line,
            CHECK_ID,
            sev,
            f"function '{fn.name}' has {count} non-blank lines ({FUNCTION_LINE_LIMIT.describe()}); "
            "extract named helpers along real jobs",
        )
        for fn, count, sev in oversized
        if fn.start_line not in exempt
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
