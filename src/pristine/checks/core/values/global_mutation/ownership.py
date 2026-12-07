from collections.abc import Iterator
from itertools import takewhile

lazy from tree_sitter import Node

from pristine.checks.core.values.global_mutation.writes import REBIND_ACTION, SCOPE_KINDS, Mutation, scope_of
from pristine.syntax.nodes import ANONYMOUS_FUNCTION_KINDS, CALL_KINDS
from pristine.syntax.parsing import all_nodes, node_text
from pristine.syntax.python_scopes import own_nodes

COMPARISON_KINDS = frozenset({"comparison_operator", "binary_expression"})
LOOKUP_METHODS = frozenset({"get", "has"})
MEMBERSHIP_OPERATORS = frozenset({"in", "not in"})
PARAMETER_FIELDS = ("name", "pattern")
PARAMETER_HOLDERS = frozenset({"typed_parameter", "list_splat_pattern", "dictionary_splat_pattern"})
REGISTRATION_KINDS = frozenset({"identifier"})
NEGATION_KINDS = frozenset({"not_operator", "unary_expression"})
NEGATION_OPERATORS = frozenset({"not", "!"})
EQUALITY_OPERATORS = frozenset({"is", "==", "==="})
INEQUALITY_OPERATORS = frozenset({"is not", "!=", "!=="})
BLOCK_KINDS = frozenset({"block", "statement_block", "module", "program"})
EMPTY_KINDS = frozenset({"none", "null", "undefined"})
ASSIGNMENT_KINDS = frozenset({"assignment", "assignment_expression", "augmented_assignment_expression"})


def names_in(node: Node | None) -> set[str]:
    return set() if node is None else {node_text(each) or "" for each in all_nodes(node) if each.type == "identifier"}


def unparenthesized(node: Node | None) -> Node | None:
    while node is not None and node.type == "parenthesized_expression" and node.named_children:
        node = node.named_children[0]
    return node


def is_name(node: Node | None, name: str) -> bool:
    node = unparenthesized(node)
    return node is not None and node.type == "identifier" and node_text(node) == name


def operator_tokens(node: Node) -> set[str]:
    return {child.type for child in node.children if not child.is_named}


def is_lookup(node: Node, name: str) -> bool:
    if node.type in CALL_KINDS:
        callee = node.child_by_field_name("function")
        if callee is None:
            return False
        method = callee.child_by_field_name("attribute") or callee.child_by_field_name("property")
        return node_text(callee.child_by_field_name("object")) == name and node_text(method) in LOOKUP_METHODS
    if node.type in COMPARISON_KINDS:
        return bool(MEMBERSHIP_OPERATORS & operator_tokens(node)) and node_text(node.named_children[-1]) == name
    return False


def parameter_names(scope: Node) -> set[str]:
    holder = scope.child_by_field_name("parameters") or scope.child_by_field_name("parameter")
    if holder is None:
        return set()
    if holder.type == "identifier":
        return {node_text(holder) or ""}
    candidates = [
        *(child.child_by_field_name(field) for child in holder.named_children for field in PARAMETER_FIELDS),
        *(child for child in holder.named_children if child.type == "identifier"),
        *(child.named_children[0] for child in holder.named_children if child.type in PARAMETER_HOLDERS),
    ]
    return {node_text(node) or "" for node in candidates if node is not None and node.type == "identifier"}


def returned_values(scope: Node) -> list[Node]:
    body = scope.child_by_field_name("body")
    if scope.type == "arrow_function" and body is not None and body.type != "statement_block":
        return [body]
    return [
        node.named_children[0]
        for node in own_nodes(scope, SCOPE_KINDS)
        if node.type == "return_statement" and node.named_children
    ]


def stores_and_returns(scope: Node, mutation: Mutation, kinds: frozenset[str]) -> bool:
    stored = names_in(mutation.node) & parameter_names(scope)
    if not stored:
        return False
    values = returned_values(scope)
    return any(
        ("identifier" in kinds and node_text(value) == parameter)
        if value.type == "identifier"
        else (value.type in kinds and parameter in names_in(value))
        for parameter in stored
        for value in values
    )


def is_registration(mutation: Mutation) -> bool:
    scope = scope_of(mutation.node)
    return scope is not None and stores_and_returns(scope, mutation, REGISTRATION_KINDS)


def owned_collections(mutations: list[Mutation]) -> set[str]:
    owned: set[str] = set()
    for mutation in mutations:
        if mutation.name in owned or mutation.action == REBIND_ACTION or (scope := scope_of(mutation.node)) is None:
            continue
        start = mutation.node.start_byte
        earlier = takewhile(lambda node, start=start: node.start_byte < start, own_nodes(scope, SCOPE_KINDS))
        memoized = any(is_lookup(node, mutation.name) for node in earlier)
        if memoized or stores_and_returns(scope, mutation, ANONYMOUS_FUNCTION_KINDS):
            owned.add(mutation.name)
    return owned


def compares_with_empty(condition: Node, name: str, operators: frozenset[str]) -> bool:
    if condition.type not in COMPARISON_KINDS or not (operators & operator_tokens(condition)):
        return False
    operands = [unparenthesized(child) for child in condition.named_children]
    return any(op is not None and op.type in EMPTY_KINDS for op in operands) and any(
        is_name(op, name) for op in operands
    )


def tests_emptiness(condition: Node | None, name: str) -> bool:
    condition = unparenthesized(condition)
    if condition is None:
        return False
    if condition.type in NEGATION_KINDS and (NEGATION_OPERATORS & operator_tokens(condition)):
        return is_name(condition.named_children[-1], name)
    return compares_with_empty(condition, name, EQUALITY_OPERATORS)


def guarding_conditions(node: Node) -> Iterator[Node]:
    child, parent = node, node.parent
    while parent is not None and parent.type not in SCOPE_KINDS:
        condition = parent.child_by_field_name("condition")
        if (
            parent.type == "if_statement"
            and condition is not None
            and parent.child_by_field_name("consequence") == child
        ):
            yield condition
        child, parent = parent, parent.parent


def exits_when_present(node: Node, scope: Node, name: str) -> bool:
    consequence = node.child_by_field_name("consequence")
    if node.type != "if_statement" or consequence is None:
        return False
    cond = unparenthesized(node.child_by_field_name("condition"))
    present = cond is not None and (is_name(cond, name) or compares_with_empty(cond, name, INEQUALITY_OPERATORS))
    return present and any(
        each.type == "return_statement" and scope_of(each) == scope for each in all_nodes(consequence)
    )


def is_lazy_initialization(mutation: Mutation) -> bool:
    if any(tests_emptiness(condition, mutation.name) for condition in guarding_conditions(mutation.node)):
        return True
    scope = scope_of(mutation.node)
    if scope is None:
        return False
    statement = mutation.node
    while statement.parent is not None and statement.parent.type not in BLOCK_KINDS:
        statement = statement.parent
    block = statement.parent
    earlier = [] if block is None else block.named_children[: block.named_children.index(statement)]
    guards = [index for index, node in enumerate(earlier) if exits_when_present(node, scope, mutation.name)]
    if not guards:
        return False
    return not any(
        is_name(each.child_by_field_name("left"), mutation.name)
        for node in earlier[guards[-1] + 1 :]
        for each in all_nodes(node)
        if each.type in ASSIGNMENT_KINDS
    )
