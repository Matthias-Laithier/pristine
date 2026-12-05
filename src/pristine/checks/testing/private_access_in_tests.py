import re

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.testing.script_scopes import SCRIPT_TEST_SUFFIXES, ScriptResolution, nodes_in_spans, script_tests
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_scopes import ancestors
from pristine.syntax.python_tests import is_python_test_module

CHECK_ID = "TEST-1"
PRIVATE_NAME = re.compile(r"_[A-Za-z0-9]\w*(?<!_)")
OWN_RECEIVERS = frozenset({"self", "cls", "super()"})
DOUBLE_PREFIXES = ("mock", "fake")
EFFECTIVELY_PUBLIC = frozenset({"_meta", "_asdict", "_replace", "_fields", "_make", "_field_defaults"})
PUBLIC_MODULE_PRIVATES = frozenset({"sys._getframe", "os._exit"})
PATCH_CALLEES = re.compile(r"(\w+\.)*(patch(\.object|\.multiple|\.dict)?|setattr|delattr|spy)")
SPIES = frozenset({"vi.spyOn", "jest.spyOn", "vitest.vi.spyOn", "@jest/globals.jest.spyOn"})


def is_private(node: Node, kind: str, field: str) -> bool:
    if node.type != kind:
        return False
    name = node_text(node.child_by_field_name(field)) or ""
    return name.startswith("_") and PRIVATE_NAME.fullmatch(name) is not None


def own_members(source: ParsedFile) -> set[str]:
    members = {
        source.text_of(node.child_by_field_name("name")) or "" for node in source.nodes_of("function_definition")
    }
    members.update(
        source.text_of(node.child_by_field_name("attribute")) or ""
        for node in source.nodes_of("attribute")
        if (receiver := node.child_by_field_name("object")) is not None and source.text_of(receiver) in OWN_RECEIVERS
    )
    return members


def is_python_exempt(access: Node, receiver: Node, exempt_names: frozenset[str]) -> bool:
    recv_node = receiver.child_by_field_name("attribute") if receiver.type == "attribute" else receiver
    recv_text = node_text(recv_node) or ""
    if recv_text in OWN_RECEIVERS or recv_text.lower().startswith(DOUBLE_PREFIXES):
        return True
    inner = receiver.child_by_field_name("object")
    if (
        is_private(receiver, "attribute", "attribute")
        and inner is not None
        and not is_python_exempt(receiver, inner, exempt_names)
    ):
        return True
    name = node_text(access.child_by_field_name("attribute")) or ""
    if name in exempt_names or f"{node_text(receiver)}.{name}" in PUBLIC_MODULE_PRIVATES:
        return True
    holder = next((node for node in ancestors(access) if node.type == "call"), None)
    return holder is not None and PATCH_CALLEES.fullmatch(callee_of(holder)) is not None


def python_private_accesses(source: ParsedFile) -> list[Node]:
    accesses = [node for node in source.nodes_of("attribute") if is_private(node, "attribute", "attribute")]
    if not accesses:
        return []
    exempt_names = EFFECTIVELY_PUBLIC | own_members(source)
    return [
        node
        for node in accesses
        if (receiver := node.child_by_field_name("object")) is not None
        and not is_python_exempt(node, receiver, exempt_names)
    ]


def is_script_exempt(node: Node, resolution: ScriptResolution) -> bool:
    receiver = node.child_by_field_name("object")
    if receiver is None or (node_text(node.child_by_field_name("property")) or "") in EFFECTIVELY_PUBLIC:
        return True
    head = receiver
    while head.type == "member_expression" and (inner := head.child_by_field_name("object")) is not None:
        head = inner
    head_text = node_text(head) or ""
    if head_text == "this" or head_text.lower().startswith(DOUBLE_PREFIXES):
        return True
    if is_private(receiver, "member_expression", "property") and not is_script_exempt(receiver, resolution):
        return True
    call = next((holder for holder in ancestors(node) if holder.type == "call_expression"), None)
    arguments = None if call is None else call.child_by_field_name("arguments")
    if call is None or arguments is None or not arguments.named_child_count or resolution.qualified(call) not in SPIES:
        return False
    first = arguments.named_children[0]
    return first.start_byte <= node.start_byte and node.end_byte <= first.end_byte


def _is_private_member(node: Node, parsed: ParsedFile, field: str) -> bool:
    name = parsed.text_of(node.child_by_field_name(field))
    return name is not None and name.startswith("_") and PRIVATE_NAME.fullmatch(name) is not None


def _script_private_accesses(parsed: ParsedFile) -> list[Node]:
    if not parsed.pure_path.name.endswith(SCRIPT_TEST_SUFFIXES):
        return []
    private_members = [
        node for node in parsed.nodes_of("member_expression") if _is_private_member(node, parsed, "property")
    ]
    if not private_members:
        return []
    tests = script_tests(parsed)
    return [
        node
        for node in nodes_in_spans(private_members, tests.callbacks)
        if not is_script_exempt(node, tests.resolution)
    ]


def check_private_access_in_tests(parsed: ParsedFile) -> list[Finding]:
    if not parsed.is_test or "_" not in parsed.text or "." not in parsed.text:
        return []
    if parsed.language == "python":
        accesses = python_private_accesses(parsed) if is_python_test_module(parsed) else []
    elif parsed.language in SCRIPT_LANGUAGES:
        accesses = _script_private_accesses(parsed)
    else:
        return []
    return [
        Finding(
            parsed.path,
            line_of(node),
            CHECK_ID,
            Severity.WARNING,
            f"test reaches into private attribute '{parsed.text_of(node)}'; "
            "assert on the public outcome instead: return values, persisted state, emitted events, or calls to fakes",
        )
        for node in accesses
    ]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Private State in Tests",
    summary=(
        "Python test modules (test paths that define test functions or classes, and conftest.py) reading or "
        "writing a single-underscore private attribute of an object other than self or cls. Mock and monkeypatch targets, mock* and fake* variables, and framework privates such as "
        "_meta, _asdict, _replace, _fields, sys._getframe, and os._exit are exempt. "
        "JS/TS/TSX .test/.spec callbacks also check single-underscore members, exempting this, mock/fake "
        "receivers, framework privates and Jest/Vitest spyOn targets."
    ),
    run=check_private_access_in_tests,
)
