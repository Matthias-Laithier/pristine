import re
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of
from pristine.syntax.python_calls import import_bindings

CHECK_ID = "SAFE-14"
SCRIPT_LANGUAGES = frozenset({"typescript", "tsx"})
TYPING_MODULES = frozenset({"typing", "typing_extensions"})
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
ANY_FIX = (
    "annotate the real type, or 'object'/'unknown' narrowed by parsing — "
    "do NOT trade Any/any for cast, 'as unknown as T', or ignore pragmas"
)
CAST_FIX = "narrow with a runtime check, or parse the value"
SUPPRESSION_FIX = "fix the type error, or name its error code inside the service wrapping the untyped dependency"
ASSERTION_FIX = "narrow with an explicit check that handles the missing value"


def _bound_targets(bindings: dict[str, str], names: frozenset[str], attr: str) -> frozenset[str]:
    return frozenset(
        f"{local}.{attr}" if target in TYPING_MODULES else local
        for local, target in bindings.items()
        if target in names or target in TYPING_MODULES
    )


def _is_target_ref(parsed: ParsedFile, node: Node | None, targets: frozenset[str]) -> bool:
    if node is None or node.type not in REFERENCE_KINDS:
        return False
    if node.parent is not None and node.parent.type == "attribute":
        return False
    return parsed.text_of(node) in targets


def _python_any_findings(parsed: ParsedFile, any_targets: frozenset[str]) -> Iterator[Finding]:
    any_uses = {
        inner.start_byte: inner
        for annotation in parsed.nodes_of("type")
        if any(target in (parsed.text_of(annotation) or "") for target in any_targets)
        for inner in all_nodes(annotation)
        if _is_target_ref(parsed, inner, any_targets)
    }
    for use in any_uses.values():
        yield Finding(
            parsed.path, line_of(use), CHECK_ID, Severity.ERROR, f"'{parsed.text_of(use)}' in an annotation; {ANY_FIX}"
        )


def _python_cast_findings(parsed: ParsedFile, cast_targets: frozenset[str]) -> Iterator[Finding]:
    for node in parsed.nodes_of("call"):
        if _is_target_ref(parsed, node.child_by_field_name("function"), cast_targets):
            yield Finding(
                parsed.path,
                line_of(node),
                CHECK_ID,
                Severity.WARNING,
                f"'cast' asserts a type the checker cannot verify; {CAST_FIX}",
            )


def python_escapes(parsed: ParsedFile) -> Iterator[Finding]:
    text = parsed.text
    if parsed.is_ascii and ("typing" not in text or ("Any" not in text and "cast" not in text)):
        return
    bindings = import_bindings(parsed)
    if (any_targets := _bound_targets(bindings, ANY_NAMES, "Any")) and (
        not parsed.is_ascii or any(target in text for target in any_targets)
    ):
        yield from _python_any_findings(parsed, any_targets)
    if (cast_targets := _bound_targets(bindings, CAST_NAMES, "cast")) and (
        not parsed.is_ascii or any(target in text for target in cast_targets)
    ):
        yield from _python_cast_findings(parsed, cast_targets)


def assertion_parts(node: Node) -> tuple[Node, Node]:
    expression, target = node.named_children[0], node.named_children[-1]
    if node.type == "type_assertion":
        target, expression = expression.named_children[0], target
    while expression.type == "parenthesized_expression":
        expression = expression.named_children[0]
    return expression, target


def remains_unknown(parsed: ParsedFile, node: Node) -> bool:
    results: dict[int, bool] = {}
    for current in reversed(list(all_nodes(node))):
        values = [results[child.id] for child in current.named_children] if current.type in UNKNOWN_COMPOSITES else []
        combined = any(values) if current.type == "union_type" else bool(values) and all(values)
        results[current.id] = combined or (current.type == "predefined_type" and parsed.text_of(current) == "unknown")
    return results[node.id]


def double_assertion_through_unknown(parsed: ParsedFile, node: Node) -> bool:
    if node.type not in ASSERTION_KINDS or len(node.named_children) < ASSERTION_PART_COUNT:
        return False
    expression, target = assertion_parts(node)
    if expression.type not in ASSERTION_KINDS or len(expression.named_children) < ASSERTION_PART_COUNT:
        return False
    _, intermediate = assertion_parts(expression)
    return remains_unknown(parsed, intermediate) and not remains_unknown(parsed, target)


def script_escapes(parsed: ParsedFile) -> Iterator[Finding]:
    text, by_type = parsed.text, parsed.nodes_by_type
    any_nodes = by_type.get("predefined_type", ()) if "any" in text else ()
    for node in any_nodes:
        if parsed.text_of(node) == "any":
            yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, f"'any' type; {ANY_FIX}")
    non_null_nodes = by_type.get("non_null_expression", ()) if "!" in text else ()
    for node in non_null_nodes:
        yield Finding(
            parsed.path,
            line_of(node),
            CHECK_ID,
            Severity.WARNING,
            f"non-null assertion '{parsed.text_of(node)}'; {ASSERTION_FIX}",
        )
    assertion_nodes = parsed.nodes_of(*ASSERTION_KINDS) if "unknown" in text else ()
    for node in assertion_nodes:
        if double_assertion_through_unknown(parsed, node):
            yield Finding(
                parsed.path,
                line_of(node),
                CHECK_ID,
                Severity.WARNING,
                f"double assertion through 'unknown' asserts a type the checker cannot verify; {CAST_FIX}",
            )


def _suppression_findings(parsed: ParsedFile) -> list[Finding]:
    hint = "ignore" if parsed.language == "python" else "@ts-"
    if hint not in parsed.text:
        return []
    pattern = SUPPRESSIONS[parsed.language]
    return [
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


def check_type_escapes(parsed: ParsedFile) -> list[Finding]:
    if parsed.language not in SUPPRESSIONS or parsed.path.endswith(DECLARATION_SUFFIXES):
        return []
    scanner = python_escapes if parsed.language == "python" else script_escapes
    return [*scanner(parsed), *_suppression_findings(parsed)]


def may_escape_types(parsed: ParsedFile) -> bool:
    text = parsed.text
    if parsed.language == "python":
        return not parsed.is_ascii or "ignore" in text or ("typing" in text and ("Any" in text or "cast" in text))
    if parsed.language in SCRIPT_LANGUAGES and not parsed.path.endswith(DECLARATION_SUFFIXES):
        return "any" in text or "!" in text or "unknown" in text or "@ts-" in text
    return False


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
