from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.testing.dependent_oracles.typescript import typescript_dependent_assertions
from pristine.checks.testing.script_scopes import SCRIPT_TEST_SUFFIXES, nodes_in_spans
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of, node_text, typed_nodes
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors
from pristine.syntax.python_tests import is_python_test_module, is_test_definition

CHECK_ID = "TEST-4"
PAIR_SIZE = 2
UNITTEST_COMPARISONS = {"self.assertEqual": "==", "self.assertIs": "is"}
RAISING_FUNCTIONS = frozenset({"pytest.raises"})
RAISING_METHODS = frozenset({"self.assertRaises", "self.assertRaisesRegex"})
TEST_CASE_CLASSES = frozenset({"unittest.TestCase", "unittest.IsolatedAsyncioTestCase"})
SINGLETON_KINDS = frozenset({"true", "false", "none", "ellipsis"})
IDENTITY_KINDS = SINGLETON_KINDS | {"identifier"}
LITERAL_KINDS = (
    SINGLETON_KINDS
    | {"integer", "float", "unary_operator", "concatenated_string", "string", "string_start", "string_content"}
    | {"string_end", "escape_sequence", "tuple", "list", "set", "dictionary", "pair", "parenthesized_expression"}
)
WRAPPER_KINDS = frozenset({"expression_statement", "parenthesized_expression"})
SCRIPT_ASSERT_MARKERS = ("toBe", "toEqual", "equal", "strictEqual")
FIX = "compare against a hand-checked value or an independent invariant derived from the contract — do NOT use dummy assertions like assert True"
ALWAYS_TRUTHY_KINDS = frozenset({"true", "ellipsis"})


def _is_always_truthy_assert(node: Node) -> str | None:
    if node.type != "assert_statement" or not node.named_child_count:
        return None
    cond = unwrapped(node.named_children[0])
    if cond.type in ALWAYS_TRUTHY_KINDS:
        return f"assertion condition is always truthy literal '{normalized(cond)}'"
    if cond.type == "integer" and (txt := normalized(cond)).lstrip("+-") not in {"0", "0x0", "0b0", "0o0"}:
        return f"assertion condition is always truthy literal '{txt}'"
    if cond.type == "call" and callee_of(cond) == "isinstance":
        args = cond.child_by_field_name("arguments")
        if args is not None and args.named_child_count == PAIR_SIZE and normalized(args.named_child(1)) == "object":
            return "isinstance(..., object) is always true"
    return None


def normalized(node: Node) -> str:
    return " ".join((node_text(node) or "").split())


def unwrapped(node: Node) -> Node:
    return unwrapped(node.named_children[0]) if node.type in WRAPPER_KINDS and node.named_child_count == 1 else node


def compared_pair(node: Node) -> tuple[Node, Node, str] | None:
    if node.type == "assert_statement" and node.named_child_count:
        condition = unwrapped(node.named_children[0])
        operators = [child.type for child in condition.children if not child.is_named]
        operands, operator = (
            (condition.named_children, operators[0])
            if condition.type == "comparison_operator" and len(operators) == 1
            else ([], None)
        )
    elif node.type == "call" and (operator := UNITTEST_COMPARISONS.get(callee_of(node))) is not None:
        arguments = node.child_by_field_name("arguments")
        operands = [] if arguments is None else arguments.named_children[:PAIR_SIZE]
    else:
        return None
    return (
        (unwrapped(operands[0]), unwrapped(operands[1]), operator)
        if operator in ("==", "is") and len(operands) == PAIR_SIZE
        else None
    )


def is_test_case(definition: Node, bindings: dict[str, str], classes: dict[str, Node]) -> bool:
    superclasses = definition.child_by_field_name("superclasses")
    for base in () if superclasses is None else superclasses.named_children:
        name = normalized(base)
        local = classes.get(name)
        if qualified_callee(name, bindings) in TEST_CASE_CLASSES or (
            local is not None and local is not definition and is_test_case(local, bindings, classes)
        ):
            return True
    return False


class RaisingContexts:
    def __init__(self, source: Node | ParsedFile) -> None:
        self.bindings = import_bindings(source)
        self.classes = {
            node_text(node.child_by_field_name("name")) or "": node for node in typed_nodes(source, "class_definition")
        }

    def raises(self, call: Node) -> bool:
        callee = callee_of(call)
        if qualified_callee(callee, self.bindings) in RAISING_FUNCTIONS:
            return True
        defn = (
            next((h for h in ancestors(call) if h.type == "class_definition"), None)
            if callee in RAISING_METHODS
            else None
        )
        return defn is not None and is_test_case(defn, self.bindings, self.classes)

    def opens(self, statement: Node) -> bool:
        return any(
            (v := item.child_by_field_name("value")) is not None and v.type == "call" and self.raises(v)
            for item in all_nodes(statement.named_children[0])
            if item.type == "with_item"
        )

    def encloses(self, node: Node) -> bool:
        for holder in ancestors(node):
            if is_test_definition(holder):
                return False
            if holder.type == "with_statement" and self.opens(holder):
                return True
        return False


def cannot_differ(side: Node, operator: str) -> bool:
    return (
        side.type in IDENTITY_KINDS
        if operator == "is"
        else all(n.type in LITERAL_KINDS for n in all_nodes(side) if n.is_named)
    )


def _tautology_reason(node: Node) -> str | None:
    if (always := _is_always_truthy_assert(node)) is not None:
        return always
    if (pair := compared_pair(node)) is None:
        return None
    left, right, operator = pair
    left_text = normalized(left)
    if left_text != normalized(right) or not cannot_differ(left, operator):
        return None
    return f"both sides of the assertion are the same expression '{left_text}'"


def dependent_assertions(source: ParsedFile) -> Iterator[tuple[Node, str]]:
    if "assert" not in source.text:
        return
    tests = [node for node in source.nodes_of("function_definition") if is_test_definition(node)]
    if not tests:
        return
    raw = (
        source.nodes_of("assert_statement", "call")
        if "assertEqual" in source.text or "assertIs" in source.text
        else source.nodes_of("assert_statement")
    )
    contexts: RaisingContexts | None = None
    for node in nodes_in_spans(raw, tests):
        if (reason := _tautology_reason(node)) is None:
            continue
        contexts = contexts or RaisingContexts(source)
        if not contexts.encloses(node):
            yield node, reason


def _assertions_for(parsed: ParsedFile) -> Iterator[tuple[Node, str]] | None:
    if parsed.language == "python":
        if "assert" not in parsed.text or not parsed.is_test or not is_python_test_module(parsed):
            return None
        return dependent_assertions(parsed)
    if parsed.language not in SCRIPT_LANGUAGES or not parsed.path.endswith(SCRIPT_TEST_SUFFIXES):
        return None
    if not any(marker in parsed.text for marker in SCRIPT_ASSERT_MARKERS) or not parsed.is_test:
        return None
    return typescript_dependent_assertions(parsed)


def check_dependent_oracles(parsed: ParsedFile) -> list[Finding]:
    assertions = _assertions_for(parsed)
    if assertions is None:
        return []
    return [
        Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, f"{problem}, so it cannot fail; {FIX}")
        for node, problem in assertions
    ]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Tautological Assertions",
    summary=(
        "Python test functions asserting == between two identical literals, or is between two identical names "
        "or singletons (True, False, None, ...). Assertions inside pytest.raises blocks, or assertRaises blocks of unittest TestCase classes, are exempt. "
        "JS/TS/TSX .test/.spec callbacks check Jest/Vitest expect.toBe/toEqual and node:assert equal/strictEqual "
        "with identical literals or the same identifier; repeated effectful expressions are not reported."
    ),
    run=check_dependent_oracles,
)
