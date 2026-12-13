from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.clients.literals import string_content
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, compact_text, line_of, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_strings import is_constant_string

CHECK_ID = "SAFE-37"
MIN_COMPARISON_OPERANDS = 2
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
PYTHON_TEST_MODULES = frozenset({"pytest", "unittest", "_pytest"})
PYTHON_TEST_ENV_KEYS = frozenset({"PYTEST_CURRENT_TEST", "TESTING", "TEST_MODE", "IS_TEST", "UNIT_TEST", "IN_TEST"})
PYTHON_ENV_NAME_KEYS = frozenset({"ENV", "APP_ENV", "ENVIRONMENT", "NODE_ENV"})
PYTHON_ENV_CALLS = frozenset({"os.getenv", "os.environ.get"})
PYTHON_WRITE_TARGETS = {"assignment": "left", "augmented_assignment": "left"}
TEST_ENV_VALUES = frozenset({"test", "testing"})
SCRIPT_TEST_ENV_KEYS = frozenset({"VITEST", "JEST_WORKER_ID", "TESTING", "TEST_MODE"})
SCRIPT_ENV_EQ_OPS = frozenset({"===", "!==", "==", "!="})
SCRIPT_DIRECT_KEYS: dict[str, frozenset[str]] = {
    "process.env": SCRIPT_TEST_ENV_KEYS,
    "import.meta.env": frozenset({"VITEST"}),
    "globalThis": frozenset({"__TEST__"}),
}
BACKDOOR_FIX = "inject test dependencies explicitly instead of branching on test-runtime indicators"


def _error(path: str, node: Node, detail: str) -> Finding:
    return Finding(path, line_of(node), CHECK_ID, Severity.ERROR, f"{detail}; {BACKDOOR_FIX}")


def _may_have_test_backdoor(parsed: ParsedFile) -> bool:
    if parsed.is_test or parsed.path.endswith(DECLARATION_SUFFIXES):
        return False
    text = parsed.text
    if parsed.language == "python":
        return ("modules" in text or "environ" in text or "getenv" in text) and ("test" in text or "TEST" in text)
    if parsed.language in SCRIPT_LANGUAGES:
        has_src = "process.env" in text or "import.meta.env" in text or "__TEST__" in text
        return has_src and ("test" in text or "TEST" in text or "JEST_WORKER_ID" in text)
    return False


def _py_string(node: Node | None) -> str | None:
    return None if node is None or not is_constant_string(node) else (node_text(node) or "").strip("'\"")


def _py_env_read_key(node: Node, bindings: dict[str, str]) -> str | None:
    if node.type == "call":
        callee = callee_of(node)
        if callee not in PYTHON_ENV_CALLS and qualified_callee(callee, bindings) not in PYTHON_ENV_CALLS:
            return None
        args = node.child_by_field_name("arguments")
        return _py_string(args.named_child(0)) if args is not None and args.named_child_count else None
    if node.type != "subscript":
        return None
    value = compact_text(node.child_by_field_name("value"))
    if value != "os.environ" and qualified_callee(value, bindings) != "os.environ":
        return None
    parent = node.parent
    is_write = parent is not None and (
        parent.child_by_field_name(PYTHON_WRITE_TARGETS.get(parent.type, "")) == node
        or parent.type == "delete_statement"
    )
    return None if is_write else _py_string(node.child_by_field_name("subscript"))


def _unwrap_py_env_expr(node: Node, bindings: dict[str, str]) -> str | None:
    if (key := _py_env_read_key(node, bindings)) is not None:
        return key
    fn = node.child_by_field_name("function") if node.type == "call" else None
    if fn is None or fn.type != "attribute":
        return None
    if (node_text(fn.child_by_field_name("attribute")) or "") not in {"lower", "upper", "strip"}:
        return None
    target = fn.child_by_field_name("object")
    return _py_env_read_key(target, bindings) if target is not None else None


def _is_test_value_node(node: Node) -> bool:
    if (literal := _py_string(node)) is not None:
        return literal.lower() in TEST_ENV_VALUES
    if node.type in {"tuple", "list", "set"}:
        return any((item := _py_string(c)) is not None and item.lower() in TEST_ENV_VALUES for c in node.named_children)
    return False


def _python_membership_detail(left: Node, right: Node, bindings: dict[str, str]) -> str | None:
    key, target = _py_string(left), compact_text(right)
    if key in PYTHON_TEST_MODULES and target == "sys.modules":
        return f"checks '{key}' in sys.modules"
    if key in PYTHON_TEST_ENV_KEYS and (target == "os.environ" or qualified_callee(target, bindings) == "os.environ"):
        return f"checks test env var '{key}'"
    return None


def _python_comparison_finding(parsed: ParsedFile, node: Node, bindings: dict[str, str]) -> Finding | None:
    named = node.named_children
    if len(named) < MIN_COMPARISON_OPERANDS:
        return None
    ops = {child.type for child in node.children if not child.is_named}
    left, right = named[0], named[-1]
    detail = _python_membership_detail(left, right, bindings) if ops & {"in", "not in"} else None
    if detail is None and ops & {"==", "!=", "in", "not in"}:
        env_key = next(
            (
                key
                for expr, val in ((left, right), (right, left))
                if (key := _unwrap_py_env_expr(expr, bindings)) in PYTHON_ENV_NAME_KEYS and _is_test_value_node(val)
            ),
            None,
        )
        detail = None if env_key is None else f"branches on {env_key} test mode"
    return None if detail is None else _error(parsed.path, node, detail)


def _scan_python(parsed: ParsedFile) -> Iterator[Finding]:
    bindings = import_bindings(parsed)
    reported: set[int] = set()
    for node in parsed.nodes_of("comparison_operator"):
        if (finding := _python_comparison_finding(parsed, node, bindings)) is not None and finding.line not in reported:
            reported.add(finding.line)
            yield finding
    for node in parsed.nodes_of("call", "subscript"):
        key = _py_env_read_key(node, bindings)
        if key in PYTHON_TEST_ENV_KEYS and line_of(node) not in reported:
            reported.add(line_of(node))
            yield _error(parsed.path, node, f"reads test env var '{key}'")


def _script_env_target(node: Node) -> tuple[str, str] | None:
    obj = compact_text(node.child_by_field_name("object"))
    if obj not in SCRIPT_DIRECT_KEYS:
        return None
    if node.type == "member_expression":
        return obj, node_text(node.child_by_field_name("property")) or ""
    key = string_content(node.child_by_field_name("index")) if node.type == "subscript_expression" else None
    return None if key is None else (obj, key)


def _is_script_mode_ref(node: Node) -> bool:
    return _script_env_target(node) in {("process.env", "NODE_ENV"), ("import.meta.env", "MODE")}


def _script_test_literal(node: Node) -> bool:
    value = string_content(node)
    return value is not None and value.lower() in TEST_ENV_VALUES


def _script_direct_label(node: Node) -> str | None:
    ref = _script_env_target(node)
    return None if ref is None or ref[1] not in SCRIPT_DIRECT_KEYS[ref[0]] else f"{ref[0]}.{ref[1]}"


def _scan_script(parsed: ParsedFile) -> Iterator[Finding]:
    reported: set[int] = set()
    for node in parsed.nodes_of("binary_expression"):
        op = node_text(node.child_by_field_name("operator"))
        left, right = node.child_by_field_name("left"), node.child_by_field_name("right")
        if op not in SCRIPT_ENV_EQ_OPS or left is None or right is None:
            continue
        is_mode_test = (_is_script_mode_ref(left) and _script_test_literal(right)) or (
            _is_script_mode_ref(right) and _script_test_literal(left)
        )
        if is_mode_test and line_of(node) not in reported:
            reported.add(line_of(node))
            yield _error(parsed.path, node, "branches on test environment mode")
    for node in parsed.nodes_of("member_expression", "subscript_expression"):
        if (label := _script_direct_label(node)) is not None and line_of(node) not in reported:
            reported.add(line_of(node))
            yield _error(parsed.path, node, f"reads test-runtime indicator '{label}'")


def check_test_backdoors(parsed: ParsedFile) -> list[Finding]:
    if parsed.language == "python":
        return sorted(_scan_python(parsed), key=lambda finding: finding.line)
    if parsed.language in SCRIPT_LANGUAGES:
        return sorted(_scan_script(parsed), key=lambda finding: finding.line)
    return []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Test-Mode Backdoors in Production Code",
    summary=(
        "Production code branching on test-runtime indicators: Python sys.modules checks for pytest/unittest/_pytest, "
        "reads of PYTEST_CURRENT_TEST/TESTING/TEST_MODE/IS_TEST/UNIT_TEST/IN_TEST, or ENV/APP_ENV/ENVIRONMENT/NODE_ENV "
        "comparisons to test/testing; JS/TS/JSX/TSX process.env.NODE_ENV or import.meta.env.MODE comparisons to test, "
        "and reads of process.env.VITEST/JEST_WORKER_ID/TESTING/TEST_MODE, import.meta.env.VITEST, or globalThis.__TEST__. "
        "Tests, conftest.py, and .d.ts files are exempt."
    ),
    run=requiring(_may_have_test_backdoor, check_test_backdoors),
)
