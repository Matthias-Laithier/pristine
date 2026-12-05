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


def _is_test_call(parent: Node, parsed: ParsedFile | None = None, text: str | None = None) -> bool:
    if parent.type != "arguments" or (call := parent.parent) is None or call.type != "call_expression":
        return False
    if (fn := call.child_by_field_name("function")) is None:
        return False
    fn_text = (
        text[fn.start_byte : fn.end_byte]
        if text is not None
        else ((node_text(fn) if parsed is None else parsed.text_of(fn)) or "")
    )
    return fn_text.startswith(TEST_FRAMEWORK_PREFIXES) and TEST_FRAMEWORK_CALL.fullmatch(fn_text) is not None


def opens_function_scope(kind: str, parent: Node, parsed: ParsedFile | None = None) -> bool:
    if kind in NAMED_FUNCTION_KINDS:
        return True
    if kind not in ANONYMOUS_FUNCTION_KINDS:
        return False
    return parent.type in NAME_BINDING_KINDS or _is_test_call(parent, parsed)


def added_levels(node: Node, kind: str, parent: Node) -> int:
    if kind not in LEVEL_KINDS:
        return 0
    if kind not in IF_KINDS:
        return 1
    ptype = parent.type
    if ptype in ELSE_CONTAINERS or (ptype in IF_KINDS and parent.child_by_field_name("alternative") == node):
        return 0
    return 1


def _is_scope_boundary(ctype: str, up: Node, utype: str, parsed: ParsedFile, text: str | None) -> bool:
    return ctype in NAMED_FUNCTION_KINDS or (
        ctype in ANONYMOUS_FUNCTION_KINDS
        and (utype in NAME_BINDING_KINDS or (utype == "arguments" and _is_test_call(up, parsed, text)))
    )


def _scope_depth(
    node: Node, parent: Node, parsed: ParsedFile, text: str | None, memo: dict[int, tuple[Node, int]]
) -> tuple[Node, int]:
    memo_get = memo.get
    if (cached := memo_get(parent.id)) is not None:
        memo[node.id] = (cached[0], cached[1] + 1)
        return memo[node.id]
    chain: list[tuple[int, int]] = [(node.id, 1)]
    current, ctype = parent, parent.type
    while (cached := memo_get(cid := current.id)) is None:
        up = current.parent
        if up is None or _is_scope_boundary(ctype, up, up.type, parsed, text):
            cached = memo[cid] = (current, 0)
            break
        utype = up.type
        is_else_if = ctype in IF_KINDS and (
            utype in ELSE_CONTAINERS or (utype in IF_KINDS and up.child_by_field_name("alternative") == current)
        )
        chain.append((cid, 1 if ctype in LEVEL_KINDS and not is_else_if else 0))
        current, ctype = up, utype
    scope, depth = cached
    for cid, inc in reversed(chain):
        depth += inc
        memo[cid] = (scope, depth)
    return scope, depth


def _level_groups(parsed: ParsedFile) -> list[tuple[str, list[Node]]]:
    by_type = parsed.nodes_by_type
    groups = [(kind, found) for kind in LEVEL_KINDS if (found := by_type.get(kind)) is not None]
    return groups if sum(len(nodes) for _, nodes in groups) > NESTING_LIMIT.target else []


def _record_depth(deepest: dict[int, tuple[Node, int, Node]], scope: Node, depth: int, node: Node) -> None:
    current = deepest.get(scope.start_byte)
    if current is None:
        deepest[scope.start_byte] = (scope, depth, node)
        return
    prev_scope, prev_depth, prev_node = current
    if depth > prev_depth or (
        depth == prev_depth and (node.start_byte, -node.end_byte) < (prev_node.start_byte, -prev_node.end_byte)
    ):
        deepest[scope.start_byte] = (prev_scope, depth, node)


def _order_entries(
    entries: list[tuple[Node, int, Node]], groups: list[tuple[str, list[Node]]], memo: dict[int, tuple[Node, int]]
) -> list[tuple[Node, int, Node]]:
    entries.sort(key=lambda entry: entry[0].start_byte)
    if not any(entries[i][0].end_byte > entries[i + 1][0].start_byte for i in range(len(entries) - 1)):
        return entries
    first_seen: dict[int, tuple[int, int]] = {}
    for node in (n for _, nodes in groups for n in nodes):
        cached = memo.get(node.id)
        if cached is None or cached[1] <= 0:
            continue
        skey, nkey = cached[0].start_byte, (node.start_byte, -node.end_byte)
        if skey not in first_seen or nkey < first_seen[skey]:
            first_seen[skey] = nkey
    entries.sort(key=lambda entry: first_seen.get(entry[0].start_byte, (entry[2].start_byte, -entry[2].end_byte)))
    return entries


def _scan_group(
    kind: str,
    nodes: list[Node],
    parsed: ParsedFile,
    text: str | None,
    memo: dict[int, tuple[Node, int]],
    deepest: dict[int, tuple[Node, int, Node]],
) -> None:
    is_anon, is_if, target = kind in ANONYMOUS_FUNCTION_KINDS, kind in IF_KINDS, NESTING_LIMIT.target
    for node in reversed(nodes):
        if node.id in memo or (parent := node.parent) is None:
            continue
        ptype = parent.type
        if is_anon and (ptype in NAME_BINDING_KINDS or (ptype == "arguments" and _is_test_call(parent, parsed, text))):
            memo[node.id] = (node, 0)
            continue
        if is_if and (
            ptype in ELSE_CONTAINERS or (ptype in IF_KINDS and parent.child_by_field_name("alternative") == node)
        ):
            continue
        scope, depth = _scope_depth(node, parent, parsed, text, memo)
        if depth > target:
            _record_depth(deepest, scope, depth, node)


def check_nesting(parsed: ParsedFile) -> list[Finding]:
    groups = _level_groups(parsed)
    if not groups:
        return []
    memo: dict[int, tuple[Node, int]] = {}
    deepest: dict[int, tuple[Node, int, Node]] = {}
    text = parsed.text if parsed.is_ascii else None
    for kind, nodes in groups:
        _scan_group(kind, nodes, parsed, text, memo, deepest)
    if not deepest:
        return []
    entries = list(deepest.values())
    if len(entries) > 1:
        entries = _order_entries(entries, groups, memo)
    findings = []
    for scope, depth, node in entries:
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
