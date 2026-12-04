from collections import defaultdict
from collections.abc import Iterator
from dataclasses import dataclass, field

lazy from tree_sitter import Node

from pristine.checks.testing.script_scopes import script_tests
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_scopes import ancestors

CHECK_ID = "TEST-7"
EXISTENCE_MATCHERS = frozenset({"toBeDefined", "toBeTruthy"})
NEGATED_EXISTENCE_MATCHERS = frozenset({"toBeNull", "toBeUndefined"})
EXPECT_CALLEES = frozenset({"expect", "expect.soft", "expect.poll", "expect.element"})
HELPER_PREFIXES = ("assert", "expect")
FN_VALUE_KINDS = frozenset({"function_declaration", "arrow_function", "function_expression"})
EMPTY_FIX = "assert observable outputs, state transitions, or thrown errors"
WEAK_FIX = "assert the expected value or contract invariant instead of bare existence or truthiness"


@dataclass
class _ScriptEvidence:
    asserting_locals: set[str] = field(default_factory=set)
    cb_expects: dict[int, list[list[str]]] = field(default_factory=lambda: defaultdict(list))
    cb_has_other: set[int] = field(default_factory=set)
    cb_local_calls: dict[int, set[str]] = field(default_factory=lambda: defaultdict(set))


def _expect_matcher_chain(expect_call: Node) -> list[str]:
    chain: list[str] = []
    current = expect_call
    while current.parent is not None and current.parent.type == "member_expression":
        member = current.parent
        prop = node_text(member.child_by_field_name("property"))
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


def _is_named_helper(callee: str) -> bool:
    name = callee.rsplit(".", 1)[-1].lstrip("_")
    return name not in {"assert", "expect"} and any(
        name.startswith(prefix) and len(name) > len(prefix) for prefix in HELPER_PREFIXES
    )


def _candidate_helpers(parsed: ParsedFile) -> dict[int, str]:
    helpers: dict[int, str] = {}
    for node in parsed.nodes_of("function_declaration", "variable_declarator"):
        name_node = node.child_by_field_name("name")
        body_owner = node if node.type == "function_declaration" else node.child_by_field_name("value")
        if (
            name_node is not None
            and name_node.type == "identifier"
            and body_owner is not None
            and body_owner.type in FN_VALUE_KINDS
            and (name := parsed.text_of(name_node)) is not None
        ):
            helpers[body_owner.id] = name
    return helpers


def _record_call(
    call: Node,
    callee: str,
    helper_bodies: dict[int, str],
    callback_ids: set[int],
    evidence: _ScriptEvidence,
    *,
    kind: str,
) -> None:
    chain = _expect_matcher_chain(call) if kind == "expect" else None
    marks_helper = kind in {"expect", "assert"}
    for ancestor in ancestors(call):
        aid = ancestor.id
        if marks_helper and aid in helper_bodies:
            evidence.asserting_locals.add(helper_bodies[aid])
        if aid not in callback_ids:
            continue
        if chain is not None:
            evidence.cb_expects[aid].append(chain)
        elif kind in {"assert", "named"}:
            evidence.cb_has_other.add(aid)
        else:
            evidence.cb_local_calls[aid].add(callee)


def _call_kind(callee: str, helper_names: set[str]) -> str | None:
    if callee in EXPECT_CALLEES:
        return "expect"
    if callee == "assert" or callee.startswith("assert."):
        return "assert"
    if _is_named_helper(callee):
        return "named"
    return "local" if callee in helper_names else None


def _callback_finding(path: str, cb: Node, evidence: _ScriptEvidence) -> Finding | None:
    expects = evidence.cb_expects.get(cb.id, ())
    has_other = cb.id in evidence.cb_has_other or not evidence.asserting_locals.isdisjoint(
        evidence.cb_local_calls.get(cb.id, ())
    )
    if not expects and not has_other:
        return Finding(path, line_of(cb), CHECK_ID, Severity.ERROR, f"test has no assertions; {EMPTY_FIX}")
    if expects and not has_other and all(_is_existence_matcher(chain) for chain in expects):
        return Finding(
            path, line_of(cb), CHECK_ID, Severity.WARNING, f"test only asserts existence or truthiness; {WEAK_FIX}"
        )
    return None


def script_weak_tests(parsed: ParsedFile) -> Iterator[Finding]:
    callbacks = script_tests(parsed).callbacks
    if not callbacks:
        return
    callback_ids = {cb.id for cb in callbacks}
    helper_bodies = _candidate_helpers(parsed)
    helper_names = set(helper_bodies.values())
    evidence = _ScriptEvidence()
    for call in parsed.nodes_of("call_expression"):
        callee = callee_of(call)
        if (kind := _call_kind(callee, helper_names)) is not None:
            _record_call(call, callee, helper_bodies, callback_ids, evidence, kind=kind)
    for cb in callbacks:
        if (finding := _callback_finding(parsed.path, cb, evidence)) is not None:
            yield finding
