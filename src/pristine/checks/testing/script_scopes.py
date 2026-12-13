from bisect import bisect_right
from collections.abc import Iterator
from dataclasses import dataclass

lazy from tree_sitter import Node

from pristine.clients.literals import string_content
from pristine.clients.script_calls import bound_names, function_var_names
from pristine.clients.script_calls import local_nodes as lexical_nodes
from pristine.clients.script_imports import binding_targets, import_bindings
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import FUNCTION_KINDS, SyntaxNode
from pristine.syntax.parsing import ParsedFile, node_text
from pristine.syntax.python_scopes import ancestors, own_nodes

LEXICAL_SCOPES = frozenset({"statement_block", "catch_clause", "for_statement", "for_in_statement"})
SCOPES = FUNCTION_KINDS | LEXICAL_SCOPES | {"program"}
FRAMEWORKS = frozenset({"vitest", "@jest/globals"})
GLOBALS = frozenset(
    {"test", "it", "expect", "vi", "jest", "describe", "beforeEach", "beforeAll", "Math", "setTimeout", "Date"}
) | {"fit", "fdescribe", "xit", "xtest", "xdescribe"}
TEST_NAMES = frozenset({"test", "it"})
MODIFIERS = frozenset({"only", "skip", "todo", "concurrent", "sequential", "each", "for"})
SCRIPT_TEST_SUFFIXES = tuple(
    f".{kind}.{ext}" for kind in ("test", "spec") for ext in ("ts", "tsx", "js", "jsx", "mts", "cts", "mjs", "cjs")
)
BOUND_FIELDS = {
    "variable_declarator": "name",
    "function_declaration": "name",
    "class_declaration": "name",
    "required_parameter": "pattern",
    "optional_parameter": "pattern",
    "arrow_function": "parameter",
    "catch_clause": "parameter",
}


def imported_names(node: Node) -> dict[str, str]:
    module = string_content(node.child_by_field_name("source")) or ""
    members: dict[str, str] = {}
    for binding in import_bindings(node):
        for local, target in binding_targets(binding, module):
            members.setdefault(
                local, f"{module}.{target[len(module) + 1 :]}" if binding.type == "named_imports" else module
            )
    return members


def bound_by(node: Node) -> set[str]:
    if node.type in {"assignment_expression", "augmented_assignment_expression"}:
        target = node.child_by_field_name("left")
        return {node_text(target) or ""} if target is not None and target.type == "identifier" else set()
    if node.type == "for_in_statement":
        return (
            bound_names(node.child_by_field_name("left"))
            if node_text(node.child_by_field_name("kind")) in {"let", "const"}
            else set()
        )
    return bound_names(node.child_by_field_name(BOUND_FIELDS.get(node.type, "")))


def scope_bindings(scope: Node) -> dict[str, str | None]:
    imports: dict[str, str | None] = {}
    local = bound_by(scope)
    for node in own_nodes(scope, SCOPES):
        if node.type == "import_statement":
            imports = imported_names(node) | imports
        elif node.type not in LEXICAL_SCOPES:
            local |= bound_by(node)
    if scope.type in FUNCTION_KINDS | {"program"}:
        for node in lexical_nodes(scope, include_blocks=True):
            local |= function_var_names(node)
    return imports | {name: None for name in local}


class ScriptResolution:
    def __init__(self) -> None:
        self.scopes: dict[Node, dict[str, str | None]] = {}
        self.calls: dict[Node, str] = {}

    def binding(self, scope: Node, name: str) -> tuple[bool, str | None]:
        if scope not in self.scopes:
            self.scopes[scope] = scope_bindings(scope)
        bindings = self.scopes[scope]
        return (True, bindings[name]) if name in bindings else (False, None)

    def qualified(self, call: Node) -> str:
        if call not in self.calls:
            head, sep, tail = callee_of(call).partition(".")
            binding = resolve(head, call, self)
            self.calls[call] = f"{binding}{sep}{tail}" if binding is not None else ""
        return self.calls[call]


def resolve(name: str, at: Node, resolution: ScriptResolution) -> str | None:
    for scope in (holder for holder in ancestors(at) if holder.type in SCOPES):
        found, value = resolution.binding(scope, name)
        if found:
            return value
    return name if name in GLOBALS else None


def _call_target_for_framework(call: Node) -> Node:
    fn = call.child_by_field_name("function")
    if fn is not None and fn.type == "call_expression":
        inner = fn.child_by_field_name("function")
        if inner is not None and (callee_of(fn).rsplit(".", 1)[-1] in {"each", "for"}):
            return fn
    return call


def framework_call(call: Node, names: frozenset[str], resolution: ScriptResolution) -> bool:
    target = _call_target_for_framework(call)
    _, sep, tail = callee_of(target).partition(".")
    if sep:
        members = tail.split(".")
        if members[0] not in names | MODIFIERS or not MODIFIERS.issuperset(members[1:]):
            return False
    parts = resolution.qualified(target).split(".")
    if parts[0] in FRAMEWORKS:
        parts = parts[1:]
    return bool(parts) and parts[0] in names and MODIFIERS.issuperset(parts[1:])


def callback(call: Node) -> Node | None:
    args = call.child_by_field_name("arguments")
    return None if args is None else next((n for n in reversed(args.named_children) if n.type in FUNCTION_KINDS), None)


@dataclass(frozen=True)
class ScriptTests:
    resolution: ScriptResolution
    callbacks: list[SyntaxNode]


def resolved_tests(parsed: ParsedFile) -> ScriptTests:
    resolution = ScriptResolution()
    callbacks = (
        [
            body
            for call in parsed.nodes_of("call_expression")
            if (body := callback(call)) is not None and framework_call(call, TEST_NAMES, resolution)
        ]
        if parsed.language in SCRIPT_LANGUAGES and parsed.pure_path.name.endswith(SCRIPT_TEST_SUFFIXES)
        else []
    )
    return ScriptTests(resolution, callbacks)


def script_tests(parsed: ParsedFile) -> ScriptTests:
    return parsed.shared(ScriptTests, resolved_tests)


def owned_calls(scope: Node) -> Iterator[Node]:
    return (node for node in own_nodes(scope, FUNCTION_KINDS) if node.type == "call_expression")


def nodes_in_spans(nodes: list[Node], containers: list[Node]) -> list[Node]:
    if not nodes or not containers:
        return []
    starts: list[int] = []
    ends: list[int] = []
    for start, end in sorted((node.start_byte, node.end_byte) for node in containers):
        if starts and start <= ends[-1]:
            ends[-1] = max(ends[-1], end)
        else:
            starts.append(start)
            ends.append(end)
    return [
        node for node in nodes if (idx := bisect_right(starts, node.start_byte) - 1) >= 0 and node.end_byte <= ends[idx]
    ]
