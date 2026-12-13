lazy from tree_sitter import Node

from pristine.syntax.parsing import ParsedFile

CHECK_ID = "TEST-7"
WEAK_FIX = (
    "assert the expected value or contract invariant instead of bare existence or truthiness — "
    "do NOT add dummy/tautological assertions like assert True or assert x == x"
)
MOCK_ONLY_FIX = (
    "assert observable return values, outputs, or state instead of only mock interactions — "
    "do NOT add dummy assertions to silence this"
)
GUARDED_FIX = "add an unconditional assertion so the test cannot pass silently when the branch or loop is skipped"
NON_EMPTY_ITERABLES = frozenset({"tuple", "list", "set", "dictionary", "array"})
ITERABLE_WRAPPERS = frozenset({"enumerate", "reversed"})
STATIC_LOOP_KINDS = frozenset({"for_statement", "for_in_statement"})
RANGE_PAIR_ARGS = 2


def fast_callee(parsed: ParsedFile, call: Node) -> str:
    text = parsed.text_of(call.child_by_field_name("function")) or ""
    return "".join(text.split()) if (" " in text or "\n" in text or "\t" in text or "\r" in text) else text


def _int_literal(node: Node | None) -> int | None:
    if node is None or node.type != "integer" or node.text is None:
        return None
    try:
        return int(node.text.decode("utf-8"), 0)
    except ValueError:
        return None


def _is_nonempty_range(args: Node) -> bool:
    if args.named_child_count == 1:
        val = _int_literal(args.named_child(0))
        return val is not None and val > 0
    if args.named_child_count == RANGE_PAIR_ARGS:
        start, stop = _int_literal(args.named_child(0)), _int_literal(args.named_child(1))
        return start is not None and stop is not None and stop > start
    return False


def _is_nonempty_call(node: Node) -> bool:
    fn, args = node.child_by_field_name("function"), node.child_by_field_name("arguments")
    if fn is None or fn.text is None or args is None:
        return False
    name = fn.text.decode("utf-8")
    if name in ITERABLE_WRAPPERS and args.named_child_count >= 1:
        return _is_nonempty_iterable(args.named_child(0))
    return name == "range" and _is_nonempty_range(args)


def _is_nonempty_iterable(node: Node | None) -> bool:
    if node is None:
        return False
    if node.type == "parenthesized_expression" and node.named_child_count == 1:
        return _is_nonempty_iterable(node.named_child(0))
    if node.type in NON_EMPTY_ITERABLES:
        return node.named_child_count > 0
    return node.type == "call" and _is_nonempty_call(node)


def _is_effective_guard(parent: Node, guard_kinds: frozenset[str]) -> bool:
    if parent.type not in guard_kinds:
        return False
    return not (parent.type in STATIC_LOOP_KINDS and _is_nonempty_iterable(parent.child_by_field_name("right")))


def is_guarded(node: Node, owner_id: int, guard_kinds: frozenset[str]) -> bool:
    parent = node.parent
    while parent is not None and parent.id != owner_id:
        if _is_effective_guard(parent, guard_kinds):
            return True
        parent = parent.parent
    return False
