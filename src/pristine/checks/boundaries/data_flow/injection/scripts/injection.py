from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.injection.scripts.values import (
    DEFAULT,
    NAMESPACE,
    is_built,
    is_trusted,
    script_imports,
)
from pristine.syntax.calls import calls_of
from pristine.syntax.parsing import ParsedFile, node_text

MARKUP_PROPERTIES = frozenset({"innerHTML", "outerHTML"})
ASSIGNMENT_KINDS = frozenset({"assignment_expression", "augmented_assignment_expression"})
DANGEROUS_ATTRIBUTE = "dangerouslySetInnerHTML"
RAW_UNSAFE_METHODS = frozenset({"$queryRawUnsafe", "$executeRawUnsafe"})
CHILD_PROCESS_MODULES = frozenset({"child_process", "node:child_process"})
SHELL_EXECUTORS = frozenset({"exec", "execSync"})
PROMISIFIERS = frozenset({"promisify", "util.promisify"})
MARKUP_FIX = "render text through the framework or textContent, or sanitize the markup at one owning boundary"
RAW_FIX = "use the tagged $queryRaw or $executeRaw template, which binds every value"
EVAL_FIX = "parse the value into data, such as with JSON.parse"
SHELL_FIX = "pass an argument list to execFile or spawn without a shell"


def child_process_bindings(parsed: ParsedFile) -> dict[str, str]:
    bindings = {
        local: NAMESPACE if member in {DEFAULT, NAMESPACE} else member
        for local, (source, member) in script_imports(parsed).items()
        if source in CHILD_PROCESS_MODULES
    }
    if not bindings:
        return {}
    for node in parsed.nodes_of("variable_declarator"):
        value = node.child_by_field_name("value")
        if (
            value is None
            or value.type != "call_expression"
            or parsed.text_of(value.child_by_field_name("function")) not in PROMISIFIERS
        ):
            continue
        args = value.child_by_field_name("arguments")
        target = bindings.get(parsed.text_of(args.named_children[0]) or "") if args and args.named_children else None
        if target is not None:
            bindings[parsed.text_of(node.child_by_field_name("name")) or ""] = target
    return bindings


def scan_processes(parsed: ParsedFile) -> Iterator[tuple[Node, str]]:
    if "child_process" not in parsed.text or not (bindings := child_process_bindings(parsed)):
        return
    for node, callee, arguments in calls_of(parsed, "call_expression"):
        receiver, _, member = callee.rpartition(".")
        is_shell = (
            bindings.get(receiver) == NAMESPACE and member in SHELL_EXECUTORS
            if receiver
            else bindings.get(callee) in SHELL_EXECUTORS
        )
        if arguments and is_shell and is_built(arguments[0], parsed):
            yield node, f"'{callee}' runs a shell command built from non-literal values; {SHELL_FIX}"


def html_values(attribute: Node) -> list[Node]:
    return [
        pair.child_by_field_name("value") or pair
        for expr in attribute.named_children
        if expr.type == "jsx_expression"
        for obj in expr.named_children
        if obj.type == "object"
        for pair in obj.named_children
        if pair.type == "pair" and node_text(pair.child_by_field_name("key")) == "__html"
    ]


def markup_injection(node: Node, parsed: ParsedFile) -> str | None:
    if (
        node.type == "jsx_attribute"
        and node.named_children
        and parsed.text_of(node.named_children[0]) == DANGEROUS_ATTRIBUTE
    ):
        return (
            f"'{DANGEROUS_ATTRIBUTE}' renders non-literal markup; {MARKUP_FIX}"
            if not all(is_trusted(value, parsed) for value in html_values(node))
            else None
        )
    left, right = node.child_by_field_name("left"), node.child_by_field_name("right")
    if node.type not in ASSIGNMENT_KINDS or left is None or right is None or left.type != "member_expression":
        return None
    prop = parsed.text_of(left.child_by_field_name("property"))
    return (
        f"'{prop}' receives non-literal markup; {MARKUP_FIX}"
        if prop in MARKUP_PROPERTIES and not is_trusted(right, parsed)
        else None
    )


def evaluation_injection(node: Node, parsed: ParsedFile) -> str | None:
    if node.type not in {"call_expression", "new_expression"}:
        return None
    function = node.child_by_field_name("function") or node.child_by_field_name("constructor")
    name = parsed.text_of(function) or ""
    method = None if function is None else parsed.text_of(function.child_by_field_name("property"))
    is_raw = node.type == "call_expression" and method in RAW_UNSAFE_METHODS
    is_evaluator = (node.type, name) in {("call_expression", "eval"), ("new_expression", "Function")}
    if not (is_raw or is_evaluator):
        return None
    args_node = node.child_by_field_name("arguments")
    arguments = [] if args_node is None else args_node.named_children
    if is_raw and arguments and not is_trusted(arguments[0], parsed):
        return f"'{method}' runs SQL built from non-literal values; {RAW_FIX}"
    return (
        f"'{name}' evaluates a non-literal value as code; {EVAL_FIX}"
        if is_evaluator and not all(is_trusted(arg, parsed) for arg in arguments)
        else None
    )


def scan_script(parsed: ParsedFile) -> Iterator[tuple[Node, str]]:
    yield from scan_processes(parsed)
    text = parsed.text
    kinds: list[str] = []
    if "InnerHTML" in text:
        kinds.append("jsx_attribute")
    if "innerHTML" in text or "outerHTML" in text:
        kinds.extend(ASSIGNMENT_KINDS)
    if "RawUnsafe" in text or "eval" in text:
        kinds.append("call_expression")
    if "Function" in text:
        kinds.append("new_expression")
    if not kinds:
        return
    for node in parsed.nodes_of(*kinds):
        message = (
            evaluation_injection(node, parsed)
            if node.type in {"call_expression", "new_expression"}
            else markup_injection(node, parsed)
        )
        if message is not None:
            yield node, message
