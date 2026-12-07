import re
from collections import Counter

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.nodes import COMMENT_KINDS, IF_KINDS
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "STR-8"
BINARY_ARITY = 2
DISPATCH_CASE_MINIMUM = 3
SUBJECT_PREVIEW_LENGTH = 40
EQUALITY_OPERATORS = frozenset({"==", "===", "is"})
DISJUNCTION_OPERATORS = frozenset({"||", "or"})
COMPARISON_KINDS = frozenset({"binary_expression", "comparison_operator"})
DISJUNCTION_KINDS = frozenset({"binary_expression", "boolean_operator"})
EXEMPT_SUBJECT_PREFIXES = ("typeof ",)
CONSTANT_PATTERN = re.compile(
    r"-?\s*\d[\w.]*|\"(?:[^\"\\$]|\\.)*\"|'(?:[^'\\$]|\\.)*'|`[^`$]*`|(?:\w+\.)*(?:[A-Z]\w*\.\w+|[A-Z][A-Z0-9_]+)"
)
SCRIPT_LANGUAGE_SET = frozenset(SCRIPT_LANGUAGES)
SWITCH_LANGUAGES = frozenset({"python", *SCRIPT_LANGUAGES})
CASE_KINDS = frozenset({"switch_case", "case_clause"})
LABEL_WRAPPER_KINDS = frozenset({"case_pattern", "union_pattern", "expression_list"})
CHAIN_FIX = (
    "replace it with a dict literal mapping each value to its handler, owned by this module, raising on unknown values"
)
SWITCH_FIX = (
    "prefer a dict literal mapping each value to its handler, owned by this module, raising on unknown values, "
    "unless an exhaustive match is clearer"
)


def operands(node: Node) -> list[Node]:
    return [child for child in node.named_children if child.type not in COMMENT_KINDS]


def ungrouped(node: Node) -> Node:
    while node.type == "parenthesized_expression" and len(children := operands(node)) == 1:
        node = children[0]
    return node


def is_constant(parsed: ParsedFile, node: Node) -> bool:
    return CONSTANT_PATTERN.fullmatch((parsed.text_of(ungrouped(node)) or "").strip()) is not None


def is_operation(node: Node, kinds: frozenset[str], operators: frozenset[str]) -> bool:
    if node.type not in kinds:
        return False
    tokens = {child.type for child in node.children if not child.is_named}
    return bool(tokens) and tokens <= operators


def branch_subject(parsed: ParsedFile, condition: Node) -> str | None:
    node = ungrouped(condition)
    if is_operation(node, DISJUNCTION_KINDS, DISJUNCTION_OPERATORS):
        subjects = {branch_subject(parsed, side) for side in operands(node)}
        return subjects.pop() if len(subjects) == 1 else None
    if not is_operation(node, COMPARISON_KINDS, EQUALITY_OPERATORS):
        return None
    sides = operands(node)
    if len(sides) != BINARY_ARITY:
        return None
    c0, c1 = is_constant(parsed, sides[0]), is_constant(parsed, sides[1])
    if c0 == c1:
        return None
    subject_node = sides[1] if c0 else sides[0]
    subject = " ".join((parsed.text_of(subject_node) or "").split())
    return None if subject.startswith(EXEMPT_SUBJECT_PREFIXES) else subject


def else_if_of(node: Node, *, has_field: bool) -> Node | None:
    alternative = node.child_by_field_name("alternative")
    if alternative is None and not has_field:
        children = node.children
        alternative = next((children[i + 1] for i in range(len(children) - 1) if children[i].type == "else"), None)
    if alternative is None or alternative.type in IF_KINDS:
        return alternative
    inner = operands(alternative)
    return inner[0] if len(inner) == 1 and inner[0].type in IF_KINDS else None


def chain_finding(parsed: ParsedFile, head: Node, branches: list[Node]) -> Finding | None:
    subjects: Counter[str] = Counter()
    for branch in branches:
        cond = branch.child_by_field_name("condition")
        if cond is not None and (subject := branch_subject(parsed, cond)) is not None:
            subjects[subject] += 1
    if not subjects or max(subjects.values()) < DISPATCH_CASE_MINIMUM:
        return None
    subject, count = subjects.most_common(1)[0]
    message = f"if/else-if chain compares '{subject[:SUBJECT_PREVIEW_LENGTH]}' to {count} constants; {CHAIN_FIX}"
    return Finding(parsed.path, line_of(head), CHECK_ID, Severity.ERROR, message)


def label_leaves(label: Node) -> list[Node]:
    if label.type not in LABEL_WRAPPER_KINDS:
        return [label]
    return [leaf for child in operands(label) for leaf in label_leaves(child)]


def is_constant_case(parsed: ParsedFile, case: Node) -> bool:
    value = case.child_by_field_name("value")
    labels = ([] if value is None else [value]) + [
        child for child in case.named_children if child.type == "case_pattern"
    ]
    leaves = [leaf for label in labels for leaf in label_leaves(label)]
    is_guarded = any(child.type == "if_clause" for child in case.named_children)
    return (
        bool(leaves)
        and len(operands(case)) > len(labels)
        and not is_guarded
        and all(is_constant(parsed, leaf) for leaf in leaves)
    )


def switch_finding(parsed: ParsedFile, switch: Node) -> Finding | None:
    body = switch.child_by_field_name("body")
    candidates = switch.named_children + ([] if body is None else body.named_children)
    count = sum(1 for case in candidates if case.type in CASE_KINDS and is_constant_case(parsed, case))
    if count < DISPATCH_CASE_MINIMUM:
        return None
    return Finding(
        parsed.path,
        line_of(switch),
        CHECK_ID,
        Severity.WARNING,
        f"{switch.type} dispatches on {count} constant cases; {SWITCH_FIX}",
    )


def _python_chain_findings(parsed: ParsedFile, if_nodes: list[Node]) -> list[Finding]:
    findings: list[Finding] = []
    for head in if_nodes:
        elifs = [child for child in head.children_by_field_name("alternative") if child.type == "elif_clause"]
        if len(elifs) + 1 >= DISPATCH_CASE_MINIMUM and (f := chain_finding(parsed, head, [head, *elifs])) is not None:
            findings.append(f)
    return findings


def _collect_branches(head: Node, next_if: dict[int, Node], *, has_field: bool) -> list[Node]:
    branches: list[Node] = []
    cur: Node | None = head
    while cur is not None:
        branches.append(cur)
        elifs = () if has_field else (c for c in cur.children_by_field_name("alternative") if c.type == "elif_clause")
        branches.extend(elifs)
        cur = next_if.get(cur.start_byte)
    return branches


def _general_chain_findings(parsed: ParsedFile, if_nodes: list[Node], *, has_field: bool) -> list[Finding]:
    next_if, else_ifs = dict[int, Node](), set[int]()
    for node in if_nodes:
        if (nxt := else_if_of(node, has_field=has_field)) is not None:
            next_if[node.start_byte] = nxt
            else_ifs.add(nxt.start_byte)
    if not next_if and "elif_clause" not in parsed.nodes_by_type:
        return []
    return [
        f
        for head in if_nodes
        if head.start_byte not in else_ifs
        and len(branches := _collect_branches(head, next_if, has_field=has_field)) >= DISPATCH_CASE_MINIMUM
        and (f := chain_finding(parsed, head, branches)) is not None
    ]


def _if_chain_findings(parsed: ParsedFile) -> list[Finding]:
    by_type, lang = parsed.nodes_by_type, parsed.language
    if (if_nodes := by_type.get("if_statement")) is None:
        return []
    if lang == "python":
        ok = len(by_type.get("elif_clause", ())) >= DISPATCH_CASE_MINIMUM - 1
        return _python_chain_findings(parsed, if_nodes) if ok else []
    if lang in SCRIPT_LANGUAGE_SET:
        ok = len(if_nodes) >= DISPATCH_CASE_MINIMUM and len(by_type.get("else_clause", ())) >= DISPATCH_CASE_MINIMUM - 1
        return _general_chain_findings(parsed, if_nodes, has_field=True) if ok else []
    return _general_chain_findings(parsed, if_nodes, has_field=False)


def check_dispatch_chains(parsed: ParsedFile) -> list[Finding]:
    by_type, lang = parsed.nodes_by_type, parsed.language
    findings = _if_chain_findings(parsed)
    switch_kind = "match_statement" if lang == "python" else "switch_statement" if lang in SCRIPT_LANGUAGE_SET else None
    if switch_kind is not None:
        findings.extend(f for n in by_type.get(switch_kind, ()) if (f := switch_finding(parsed, n)) is not None)
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Value Dispatch",
    summary=f"Dispatch on {DISPATCH_CASE_MINIMUM}+ constants: if/else-if chain (error), switch or match (warning).",
    run=check_dispatch_chains,
)
