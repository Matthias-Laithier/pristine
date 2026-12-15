lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Limit, Severity
from pristine.syntax.nodes import FUNCTION_KINDS, ParsedFile

CHECK_ID = "STR-2"
FUNCTION_LINE_LIMIT = Limit(target=30, hard=50)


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
    ]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Function Size",
    summary=f"Function and method length, blank lines excluded ({FUNCTION_LINE_LIMIT.describe()}).",
    run=check_function_size,
)
