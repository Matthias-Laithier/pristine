import re
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee

CHECK_ID = "SAFE-14"
SCRIPT_REQUIRED_TEXT = ("any", "!", "unknown", "@ts-ignore", "@ts-nocheck")
REQUIRED_TEXT = {"python": ("Any", "cast", "ignore"), "typescript": SCRIPT_REQUIRED_TEXT, "tsx": SCRIPT_REQUIRED_TEXT}
MENTIONS_ESCAPE = mentions_any(REQUIRED_TEXT)
ANY_NAMES = frozenset({"typing.Any", "typing_extensions.Any"})
CAST_NAMES = frozenset({"typing.cast", "typing_extensions.cast"})
REFERENCE_KINDS = frozenset({"identifier", "attribute"})
ASSERTION_KINDS = frozenset({"as_expression", "type_assertion"})
ASSERTION_PART_COUNT = 2
UNKNOWN_COMPOSITES = frozenset({"parenthesized_type", "union_type", "intersection_type"})
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
SCRIPT_SUPPRESSION = re.compile(r"(?:^|//|/\*)\s*(?P<directive>@ts-(?:ignore|nocheck))\b")
SUPPRESSIONS = {
    "python": re.compile(r"(?:^|#)\s*(?P<directive>(?:type|pyright):\s*ignore)\b(?!\[)"),
    "typescript": SCRIPT_SUPPRESSION,
    "tsx": SCRIPT_SUPPRESSION,
}
ANY_FIX = "annotate the real type, or 'object' or 'unknown' narrowed by parsing"
CAST_FIX = "narrow with a runtime check, or parse the value"
SUPPRESSION_FIX = "fix the type error, or name its error code inside the service wrapping the untyped dependency"
ASSERTION_FIX = "narrow with an explicit check that handles the missing value"


def resolves_to(node: Node | None, names: frozenset[str], bindings: dict[str, str]) -> bool:
    is_member = node is not None and node.parent is not None and node.parent.type == "attribute"
    if node is None or node.type not in REFERENCE_KINDS or is_member:
        return False
    return qualified_callee(node_text(node) or "", bindings) in names


def python_escapes(parsed: ParsedFile) -> Iterator[Finding]:
    bindings = import_bindings(parsed)
    any_uses = {
        inner.start_byte: inner
        for annotation in parsed.nodes_of("type")
        for inner in all_nodes(annotation)
        if resolves_to(inner, ANY_NAMES, bindings)
    }
    for use in any_uses.values():
        yield Finding(
            parsed.path, line_of(use), CHECK_ID, Severity.ERROR, f"'{node_text(use)}' in an annotation; {ANY_FIX}"
        )
    for node in parsed.nodes_of("call"):
        if resolves_to(node.child_by_field_name("function"), CAST_NAMES, bindings):
            yield Finding(
                parsed.path,
                line_of(node),
                CHECK_ID,
                Severity.WARNING,
                f"'cast' asserts a type the checker cannot verify; {CAST_FIX}",
            )


def assertion_parts(node: Node) -> tuple[Node, Node]:
    expression, target = node.named_children[0], node.named_children[-1]
    if node.type == "type_assertion":
        target, expression = expression.named_children[0], target
    while expression.type == "parenthesized_expression":
        expression = expression.named_children[0]
    return expression, target


def remains_unknown(node: Node) -> bool:
    results: dict[int, bool] = {}
    for current in reversed(list(all_nodes(node))):
        values = [results[child.id] for child in current.named_children] if current.type in UNKNOWN_COMPOSITES else []
        combined = any(values) if current.type == "union_type" else bool(values) and all(values)
        results[current.id] = combined or (current.type == "predefined_type" and node_text(current) == "unknown")
    return results[node.id]


def double_assertion_through_unknown(node: Node) -> bool:
    if node.type not in ASSERTION_KINDS or len(node.named_children) < ASSERTION_PART_COUNT:
        return False
    expression, target = assertion_parts(node)
    if expression.type not in ASSERTION_KINDS or len(expression.named_children) < ASSERTION_PART_COUNT:
        return False
    _, intermediate = assertion_parts(expression)
    return remains_unknown(intermediate) and not remains_unknown(target)


def script_escapes(parsed: ParsedFile) -> Iterator[Finding]:
    for node in parsed.nodes_of("predefined_type", "non_null_expression", *ASSERTION_KINDS):
        if node.type == "predefined_type" and node_text(node) == "any":
            yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, f"'any' type; {ANY_FIX}")
        if node.type == "non_null_expression":
            yield Finding(
                parsed.path,
                line_of(node),
                CHECK_ID,
                Severity.WARNING,
                f"non-null assertion '{node_text(node)}'; {ASSERTION_FIX}",
            )
        if double_assertion_through_unknown(node):
            yield Finding(
                parsed.path,
                line_of(node),
                CHECK_ID,
                Severity.WARNING,
                f"double assertion through 'unknown' asserts a type the checker cannot verify; {CAST_FIX}",
            )


def check_type_escapes(parsed: ParsedFile) -> list[Finding]:
    if parsed.language not in REQUIRED_TEXT or parsed.path.endswith(DECLARATION_SUFFIXES):
        return []
    scanner = python_escapes if parsed.language == "python" else script_escapes
    pattern = SUPPRESSIONS[parsed.language]
    suppressed = [
        Finding(
            parsed.path,
            comment.line,
            CHECK_ID,
            Severity.ERROR,
            f"'{match['directive']}' without an error code; {SUPPRESSION_FIX}",
        )
        for comment in parsed.comments
        if (match := pattern.search(comment.text)) is not None
    ]
    return [*scanner(parsed), *suppressed]


def may_escape_types(parsed: ParsedFile) -> bool:
    return (
        not parsed.path.endswith(DECLARATION_SUFFIXES) and parsed.language in REQUIRED_TEXT and MENTIONS_ESCAPE(parsed)
    )


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Type Checker Escapes",
    summary=(
        "Type checker escape hatches: Python Any in annotations and bare type: ignore or pyright: ignore "
        "(error), typing.cast (warning); TypeScript any, @ts-ignore, and @ts-nocheck (error), and non-null "
        "assertions and double assertions through unknown (warning). Declaration files are skipped."
    ),
    run=requiring(may_escape_types, check_type_escapes),
)
