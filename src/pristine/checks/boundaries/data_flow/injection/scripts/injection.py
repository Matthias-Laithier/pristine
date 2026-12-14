import re
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.injection.scripts.imports import DEFAULT, NAMESPACE, script_imports
from pristine.checks.boundaries.data_flow.injection.scripts.values import is_built, is_trusted
from pristine.syntax.parsing import ParsedFile, node_text

EVAL_LENGTH = 4
MARKUP_PROPERTIES = frozenset({"innerHTML", "outerHTML"})
ASSIGNMENT_KINDS = ("assignment_expression", "augmented_assignment_expression")
DANGEROUS_ATTRIBUTE = "dangerouslySetInnerHTML"
RAW_UNSAFE_METHODS = frozenset({"$queryRawUnsafe", "$executeRawUnsafe"})
SQL_QUERY_METHODS = frozenset({"query", "execute", "raw"})
SQL_TEMPLATE_RE = re.compile(
    r"\b(?:SELECT|INSERT\s+INTO|UPDATE\s+\w+\s+SET|DELETE\s+FROM|DROP\s+TABLE|ALTER\s+TABLE)\b", re.IGNORECASE
)
SQL_FIX = "use parameterized placeholders ($1 / ?) instead of interpolating values into a SQL template literal"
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
    if not bindings or "promisify" not in parsed.text:
        return bindings
    for node in parsed.nodes_by_type.get("variable_declarator", ()):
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


def _first_arg(node: Node) -> Node | None:
    args = node.child_by_field_name("arguments")
    return args.named_child(0) if args is not None and args.named_child_count else None


def scan_processes(parsed: ParsedFile) -> Iterator[tuple[Node, str]]:
    text = parsed.text
    if "child_process" not in text or "exec" not in text or not (bindings := child_process_bindings(parsed)):
        return
    is_ascii, text_of = parsed.is_ascii, parsed.text_of
    first_chars = {k[0] for k in bindings if k}
    for node in parsed.nodes_by_type.get("call_expression", ()):
        if is_ascii and text[node.start_byte] not in first_chars:
            continue
        if not node.named_child_count:
            continue
        fn = node.named_child(0)
        raw = text_of(fn) or ""
        callee = "".join(raw.split()) if (" " in raw or "\n" in raw or "\t" in raw or "\r" in raw) else raw
        receiver, _, member = callee.rpartition(".")
        is_shell = (
            bindings.get(receiver) == NAMESPACE and member in SHELL_EXECUTORS
            if receiver
            else bindings.get(callee) in SHELL_EXECUTORS
        )
        if is_shell and (first := _first_arg(node)) is not None and is_built(first, parsed):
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


def _all_trusted(parsed: ParsedFile, nodes: list[Node]) -> bool:
    return all(is_trusted(value, parsed) for value in nodes)


def _scan_jsx_markup(parsed: ParsedFile) -> Iterator[tuple[Node, str]]:
    text_of = parsed.text_of
    for node in parsed.nodes_by_type.get("jsx_attribute", ()):
        if not node.named_child_count or text_of(node.named_child(0)) != DANGEROUS_ATTRIBUTE:
            continue
        if not _all_trusted(parsed, html_values(node)):
            yield node, f"'{DANGEROUS_ATTRIBUTE}' renders non-literal markup; {MARKUP_FIX}"


def _scan_assignment_markup(parsed: ParsedFile) -> Iterator[tuple[Node, str]]:
    by_type, text_of = parsed.nodes_by_type, parsed.text_of
    for node in [n for kind in ASSIGNMENT_KINDS for n in by_type.get(kind, ())]:
        left = node.child_by_field_name("left")
        if left is None or left.type != "member_expression":
            continue
        prop = text_of(left.child_by_field_name("property"))
        if (
            prop in MARKUP_PROPERTIES
            and (right := node.child_by_field_name("right")) is not None
            and not is_trusted(right, parsed)
        ):
            yield node, f"'{prop}' receives non-literal markup; {MARKUP_FIX}"


def _eval_or_raw_message(parsed: ParsedFile, node: Node, *, has_raw: bool, has_eval: bool) -> str | None:
    if not node.named_child_count:
        return None
    fn = node.named_child(0)
    text, is_ascii, text_of = parsed.text, parsed.is_ascii, parsed.text_of
    if has_eval and fn.type == "identifier" and (not is_ascii or fn.end_byte - fn.start_byte == EVAL_LENGTH):
        args_node = node.child_by_field_name("arguments") if text_of(fn) == "eval" else None
        ok = args_node is None or _all_trusted(parsed, args_node.named_children)
        return None if ok else f"'eval' evaluates a non-literal value as code; {EVAL_FIX}"
    if (
        not has_raw
        or fn.type != "member_expression"
        or (is_ascii and not text.endswith("RawUnsafe", fn.start_byte, fn.end_byte))
    ):
        return None
    method = text_of(fn.child_by_field_name("property"))
    if method in RAW_UNSAFE_METHODS and (first := _first_arg(node)) is not None and not is_trusted(first, parsed):
        return f"'{method}' runs SQL built from non-literal values; {RAW_FIX}"
    return None


def _scan_call_evals(parsed: ParsedFile, *, has_raw: bool, has_eval: bool) -> Iterator[tuple[Node, str]]:
    for node in parsed.nodes_by_type.get("call_expression", ()):
        if (message := _eval_or_raw_message(parsed, node, has_raw=has_raw, has_eval=has_eval)) is not None:
            yield node, message


def _has_template_substitution(node: Node) -> bool:
    return any(c.type == "template_substitution" for c in node.named_children)


def _scan_sql_templates(parsed: ParsedFile) -> Iterator[tuple[Node, str]]:
    text_of = parsed.text_of
    for node in parsed.nodes_by_type.get("call_expression", ()):
        if not node.named_child_count:
            continue
        fn = node.named_child(0)
        if fn.type != "member_expression":
            continue
        method = text_of(fn.child_by_field_name("property"))
        if method not in SQL_QUERY_METHODS:
            continue
        first = _first_arg(node)
        if first is None or first.type != "template_string" or not _has_template_substitution(first):
            continue
        if SQL_TEMPLATE_RE.search(text_of(first) or "") is not None:
            yield node, f"'{method}()' runs SQL built with template literal interpolation; {SQL_FIX}"


def _scan_new_function(parsed: ParsedFile) -> Iterator[tuple[Node, str]]:
    text_of = parsed.text_of
    for node in parsed.nodes_by_type.get("new_expression", ()):
        ctor = node.child_by_field_name("constructor")
        if ctor is None or text_of(ctor) != "Function":
            continue
        args_node = node.child_by_field_name("arguments")
        if args_node is not None and not _all_trusted(parsed, args_node.named_children):
            yield node, f"'Function' evaluates a non-literal value as code; {EVAL_FIX}"


def scan_script(parsed: ParsedFile) -> Iterator[tuple[Node, str]]:
    by_type, text = parsed.nodes_by_type, parsed.text
    has_calls = "call_expression" in by_type
    if has_calls:
        yield from scan_processes(parsed)
    hits: list[tuple[Node, str]] = []
    if "jsx_attribute" in by_type and "InnerHTML" in text:
        hits.extend(_scan_jsx_markup(parsed))
    has_assign = "assignment_expression" in by_type or "augmented_assignment_expression" in by_type
    if has_assign and ("innerHTML" in text or "outerHTML" in text):
        hits.extend(_scan_assignment_markup(parsed))
    if has_calls and ((has_raw := "RawUnsafe" in text) or "eval" in text):
        hits.extend(_scan_call_evals(parsed, has_raw=has_raw, has_eval="eval" in text))
    if has_calls and "${" in text and (".query(" in text or ".execute(" in text or ".raw(" in text):
        hits.extend(_scan_sql_templates(parsed))
    if "new_expression" in by_type and "Function" in text:
        hits.extend(_scan_new_function(parsed))
    if len(hits) > 1:
        hits.sort(key=lambda item: item[0].start_byte)
    yield from hits
