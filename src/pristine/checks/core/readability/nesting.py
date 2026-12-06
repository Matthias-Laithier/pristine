import re
from dataclasses import dataclass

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
    SyntaxNode,
)
from pristine.syntax.parsing import ParsedFile, function_name, line_of

CHECK_ID, NESTING_LIMIT = "STR-3", Limit(target=2, hard=3)
TEST_FRAMEWORK_PREFIXES = (
    "describe",
    "context",
    "suite",
    "it",
    "test",
    "bench",
    "beforeEach",
    "afterEach",
    "beforeAll",
    "afterAll",
)
TEST_FRAMEWORK_CALL = re.compile(
    r"(describe|context|suite|it|test|bench|beforeEach|afterEach|beforeAll|afterAll)(\.\w+)*(\(.*\))?",
    re.DOTALL,
)
NESTING_KINDS = tuple(LEVEL_KINDS | NAMED_FUNCTION_KINDS)
LEVEL_ORDER = {kind: index for index, kind in enumerate(LEVEL_KINDS)}


def _is_test_call(parent: Node, parsed: ParsedFile) -> bool:
    if (call := parent.parent) is None or call.type != "call_expression":
        return False
    fn_text = parsed.text_of(call.child_by_field_name("function")) or ""
    return fn_text.startswith(TEST_FRAMEWORK_PREFIXES) and TEST_FRAMEWORK_CALL.fullmatch(fn_text) is not None


@dataclass
class _ScopeDepth:
    scope: SyntaxNode
    depth: int = 0
    deepest: SyntaxNode | None = None
    first_report: tuple[int, int] | None = None


def _opens_scope(kind: str, parent: Node | None, parsed: ParsedFile) -> bool:
    if kind in NAMED_FUNCTION_KINDS:
        return True
    if kind not in ANONYMOUS_FUNCTION_KINDS or parent is None:
        return False
    ptype = parent.type
    return ptype in NAME_BINDING_KINDS or (ptype == "arguments" and _is_test_call(parent, parsed))


def _is_else_if(node: Node, kind: str, parent: Node | None) -> bool:
    return (
        kind in IF_KINDS
        and parent is not None
        and (
            parent.type in ELSE_CONTAINERS
            or (parent.type in IF_KINDS and parent.child_by_field_name("alternative") == node)
        )
    )


def _scan_depths(parsed: ParsedFile) -> list[_ScopeDepth]:
    root = _ScopeDepth(parsed.root)
    stack: list[tuple[int, _ScopeDepth, int]] = [(root.scope.end_byte, root, 0)]
    scopes: list[_ScopeDepth] = []
    for node in parsed.nodes_of(*NESTING_KINDS):
        start = node.start_byte
        while start >= stack[-1][0]:
            stack.pop()
        _, scope, depth = stack[-1]
        kind = node.type
        parent = node.parent if kind in ANONYMOUS_FUNCTION_KINDS or kind in IF_KINDS else None
        if _opens_scope(kind, parent, parsed):
            stack.append((node.end_byte, _ScopeDepth(node), 0))
            continue
        if _is_else_if(node, kind, parent):
            continue
        depth += 1
        stack.append((node.end_byte, scope, depth))
        if scope.deepest is None:
            scopes.append(scope)
        if depth > scope.depth:
            scope.depth, scope.deepest = depth, node
        if depth > NESTING_LIMIT.target:
            order = LEVEL_ORDER[kind], -start
            scope.first_report = order if scope.first_report is None else min(scope.first_report, order)
    return scopes


def _findings_by_scope(scopes: list[_ScopeDepth]) -> dict[int, tuple[Node, int, Node, tuple[int, int]]]:
    findings: dict[int, tuple[Node, int, Node, tuple[int, int]]] = {}
    for entry in scopes:
        if entry.deepest is None or entry.first_report is None:
            continue
        start = entry.scope.start_byte
        prev = findings.get(start)
        if prev is None:
            findings[start] = entry.scope, entry.depth, entry.deepest, entry.first_report
            continue
        scope = entry.scope if entry.first_report < prev[3] else prev[0]
        depth, node = min(
            ((entry.depth, entry.deepest), (prev[1], prev[2])),
            key=lambda candidate: (-candidate[0], candidate[1].start_byte, -candidate[1].end_byte),
        )
        findings[start] = scope, depth, node, min(prev[3], entry.first_report)
    return findings


def check_nesting(parsed: ParsedFile) -> list[Finding]:
    by_type = parsed.nodes_by_type
    if sum(len(by_type.get(kind, ())) for kind in LEVEL_KINDS) <= NESTING_LIMIT.target:
        return []
    findings = []
    for scope, depth, node, _ in _findings_by_scope(_scan_depths(parsed)).values():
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
