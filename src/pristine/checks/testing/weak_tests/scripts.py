from collections import defaultdict
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.testing.script_scopes import (
    FRAMEWORKS,
    SCRIPT_TEST_SUFFIXES,
    TEST_NAMES,
    imported_names,
    script_tests,
)
from pristine.checks.testing.weak_tests.shared import (
    CHECK_ID,
    GUARDED_FIX,
    MOCK_ONLY_FIX,
    WEAK_FIX,
    fast_callee,
    is_guarded,
)
from pristine.clients.literals import string_content
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of

EXISTENCE_MATCHERS = frozenset({"toBeDefined", "toBeTruthy"})
NEGATED_EXISTENCE_MATCHERS = frozenset({"toBeNull", "toBeUndefined", "toBeFalsy"})
MOCK_MATCHER_PREFIXES = ("toHaveBeenCalled", "toBeCalled")
GUARD_KINDS = frozenset({"if_statement", "for_statement", "for_in_statement", "while_statement", "do_statement"})
EXPECT_CALLEES = frozenset({"expect", "expect.soft", "expect.poll", "expect.element"})
TEST_IMPORT_ROOTS = FRAMEWORKS | TEST_NAMES
HELPER_PREFIXES = ("assert", "expect")
FN_VALUE_KINDS = frozenset({"function_declaration", "arrow_function", "function_expression"})
EMPTY_FIX = "assert observable outputs, state transitions, or thrown errors"


class _ScriptEvidence:
    def __init__(self) -> None:
        self.asserting_locals: set[str] = set()
        self.cb_expects: dict[int, list[tuple[Node, list[str]]]] = defaultdict(list)
        self.cb_other_nodes: dict[int, list[Node]] = defaultdict(list)
        self.cb_local_calls: dict[int, list[tuple[Node, str]]] = defaultdict(list)


def _expect_matcher_chain(parsed: ParsedFile, expect_call: Node) -> list[str]:
    chain: list[str] = []
    current = expect_call
    while current.parent is not None and current.parent.type == "member_expression":
        member = current.parent
        prop = parsed.text_of(member.child_by_field_name("property"))
        if prop is not None:
            chain.append(prop)
        current = member.parent if member.parent is not None and member.parent.type == "call_expression" else member
    return chain


def _is_existence_matcher(chain: list[str]) -> bool:
    if not chain:
        return False
    matcher = chain[-1]
    return (matcher in EXISTENCE_MATCHERS and "not" not in chain) or (
        matcher in NEGATED_EXISTENCE_MATCHERS and "not" in chain
    )


def _is_existence_expect(parsed: ParsedFile, call: Node, chain: list[str]) -> bool:
    if _is_existence_matcher(chain):
        return True
    if not chain or chain[-1] not in {"toEqual", "toStrictEqual", "toMatchObject"}:
        return False
    outer = call.parent
    while outer is not None and outer.type != "call_expression":
        outer = outer.parent
    args = None if outer is None else outer.child_by_field_name("arguments")
    return (
        args is not None and args.named_child_count == 1 and parsed.text_of(args.named_child(0)) == "expect.anything()"
    )


def _is_mock_matcher(chain: list[str]) -> bool:
    return bool(chain) and chain[-1].startswith(MOCK_MATCHER_PREFIXES)


def _is_named_helper(callee: str) -> bool:
    name = callee.rsplit(".", 1)[-1].lstrip("_")
    return name not in {"assert", "expect"} and any(
        name.startswith(prefix) and len(name) > len(prefix) for prefix in HELPER_PREFIXES
    )


def _candidate_helpers(parsed: ParsedFile) -> dict[int, str]:
    helpers: dict[int, str] = {}
    for node in parsed.nodes_of("function_declaration", "variable_declarator"):
        name_node = node.child_by_field_name("name")
        owner = node if node.type == "function_declaration" else node.child_by_field_name("value")
        if owner is None or owner.type not in FN_VALUE_KINDS or name_node is None or name_node.type != "identifier":
            continue
        if (name := parsed.text_of(name_node)) is not None:
            helpers[owner.id] = name
    return helpers


def _record_call(
    parsed: ParsedFile,
    call: Node,
    callee: str,
    helper_bodies: dict[int, str],
    callback_ids: set[int],
    evidence: _ScriptEvidence,
    *,
    kind: str,
) -> None:
    chain = _expect_matcher_chain(parsed, call) if kind == "expect" else None
    marks_helper = kind in {"expect", "assert"}
    ancestor = call.parent
    while ancestor is not None:
        aid = ancestor.id
        if marks_helper and aid in helper_bodies:
            evidence.asserting_locals.add(helper_bodies[aid])
        if aid not in callback_ids:
            ancestor = ancestor.parent
            continue
        if chain is not None:
            evidence.cb_expects[aid].append((call, chain))
        elif kind in {"assert", "named"}:
            evidence.cb_other_nodes[aid].append(call)
        else:
            evidence.cb_local_calls[aid].append((call, callee))
        ancestor = ancestor.parent


def _call_kind(callee: str, helper_names: set[str]) -> str | None:
    if callee in helper_names:
        return "local"
    if "expect" not in callee and "assert" not in callee:
        return None
    if callee in EXPECT_CALLEES:
        return "expect"
    if callee == "assert" or callee.startswith("assert."):
        return "assert"
    return "named" if _is_named_helper(callee) else None


def _callback_finding(parsed: ParsedFile, cb: Node, evidence: _ScriptEvidence) -> Finding | None:
    path = parsed.path
    expects = evidence.cb_expects.get(cb.id, ())
    other_nodes = [
        *evidence.cb_other_nodes.get(cb.id, ()),
        *(node for node, name in evidence.cb_local_calls.get(cb.id, ()) if name in evidence.asserting_locals),
    ]
    all_nodes = [*(node for node, _ in expects), *other_nodes]
    if not all_nodes:
        return Finding(path, line_of(cb), CHECK_ID, Severity.ERROR, f"test has no assertions; {EMPTY_FIX}")
    if expects and not other_nodes and all(_is_existence_expect(parsed, c, chain) for c, chain in expects):
        msg = f"test only asserts existence or truthiness; {WEAK_FIX}"
        return Finding(path, line_of(cb), CHECK_ID, Severity.WARNING, msg)
    if expects and not other_nodes and all(_is_mock_matcher(chain) for _, chain in expects):
        msg = f"test only asserts mock calls; {MOCK_ONLY_FIX}"
        return Finding(path, line_of(cb), CHECK_ID, Severity.WARNING, msg)
    if all(is_guarded(node, cb.id, GUARD_KINDS) for node in all_nodes):
        msg = f"test guards every assertion inside a conditional or loop; {GUARDED_FIX}"
        return Finding(path, line_of(cb), CHECK_ID, Severity.WARNING, msg)
    return None


def _may_resolve_test(parsed: ParsedFile) -> bool:
    if not parsed.path.endswith(SCRIPT_TEST_SUFFIXES):
        return False
    globals_left = set(TEST_NAMES)
    root = parsed.root
    for stmt in parsed.nodes_of("import_statement"):
        module = string_content(stmt.child_by_field_name("source")) or ""
        if module.partition(".")[0] in TEST_IMPORT_ROOTS:
            return True
        if globals_left and stmt.parent == root:
            globals_left.difference_update(imported_names(stmt))
    return (
        any(parsed.text_of(node) in globals_left for node in parsed.nodes_of("identifier")) if globals_left else False
    )


def script_weak_tests(parsed: ParsedFile) -> Iterator[Finding]:
    if not _may_resolve_test(parsed):
        return
    callbacks = script_tests(parsed).callbacks
    if not callbacks:
        return
    callback_ids = {cb.id for cb in callbacks}
    helper_bodies = _candidate_helpers(parsed)
    helper_names = set(helper_bodies.values())
    evidence = _ScriptEvidence()
    for call in parsed.nodes_of("call_expression"):
        callee = fast_callee(parsed, call)
        if (kind := _call_kind(callee, helper_names)) is not None:
            _record_call(parsed, call, callee, helper_bodies, callback_ids, evidence, kind=kind)
    for cb in callbacks:
        if (finding := _callback_finding(parsed, cb, evidence)) is not None:
            yield finding
