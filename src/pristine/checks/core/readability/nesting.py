import re

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Limit
from pristine.syntax.nodes import (
    ANONYMOUS_FUNCTION_KINDS,
    ELSE_CONTAINERS,
    IF_KINDS,
    LEVEL_KINDS,
    NAME_BINDING_KINDS,
    NAMED_FUNCTION_KINDS,
)
from pristine.syntax.parsing import ParsedFile, function_name, line_of, node_text

CHECK_ID = "STR-3"
NESTING_LIMIT = Limit(target=2, hard=3)
TEST_FRAMEWORK_CALL = re.compile(
    r"(describe|context|suite|it|test|bench|beforeEach|afterEach|beforeAll|afterAll)(\.\w+)*(\(.*\))?",
    re.DOTALL,
)


def opens_function_scope(kind: str, parent: Node) -> bool:
    if kind in NAMED_FUNCTION_KINDS:
        return True
    if kind not in ANONYMOUS_FUNCTION_KINDS:
        return False
    if parent.type in NAME_BINDING_KINDS:
        return True
    call = parent.parent if parent.type == "arguments" else None
    return (
        call is not None
        and call.type == "call_expression"
        and TEST_FRAMEWORK_CALL.fullmatch(node_text(call.child_by_field_name("function")) or "") is not None
    )


def added_levels(node: Node, kind: str, parent: Node) -> int:
    if kind not in LEVEL_KINDS:
        return 0
    is_else_if = parent.type in ELSE_CONTAINERS or (
        parent.type in IF_KINDS and parent.child_by_field_name("alternative") == node
    )
    return int(kind not in IF_KINDS or not is_else_if)


def _scope_depth(node: Node, memo: dict[int, tuple[Node, int]]) -> tuple[Node, int]:
    chain: list[tuple[Node, Node]] = []
    current = node
    while (cached := memo.get(current.id)) is None:
        parent = current.parent
        if parent is None or opens_function_scope(current.type, parent):
            cached = (current, 0)
            memo[current.id] = cached
            break
        chain.append((current, parent))
        current = parent
    scope, depth = cached
    for child, parent in reversed(chain):
        depth += added_levels(child, child.type, parent)
        memo[child.id] = (scope, depth)
    return scope, depth


def check_nesting(parsed: ParsedFile) -> list[Finding]:
    by_type = parsed.nodes_by_type
    if sum(len(by_type.get(kind, ())) for kind in LEVEL_KINDS) <= NESTING_LIMIT.target:
        return []
    memo: dict[int, tuple[Node, int]] = {}
    deepest: dict[int, tuple[Node, int, Node]] = {}
    for node in parsed.nodes_of(*LEVEL_KINDS):
        parent = node.parent
        if parent is None or opens_function_scope(node.type, parent) or not added_levels(node, node.type, parent):
            continue
        scope, depth = _scope_depth(node, memo)
        current = deepest.get(scope.start_byte)
        if current is None or depth > current[1]:
            deepest[scope.start_byte] = (scope, depth, node)
    findings = []
    for scope, depth, node in deepest.values():
        if (severity := NESTING_LIMIT.severity_for(depth)) is None:
            continue
        name = "module level code" if scope.parent is None else f"function '{function_name(scope)}'"
        message = (
            f"{name} nests {depth} levels deep ({NESTING_LIMIT.describe()}); "
            "use guard clauses or extract the deepest block into a named helper"
        )
        findings.append(Finding(parsed.path, line_of(node), CHECK_ID, severity, message))
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Nesting Depth",
    summary=(
        f"Control-flow nesting depth per function ({NESTING_LIMIT.describe()}); else-if adds no level, "
        "a comprehension or lambda adds one."
    ),
    run=check_nesting,
)
