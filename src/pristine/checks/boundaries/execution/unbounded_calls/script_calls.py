from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.clients.literals import string_content
from pristine.reports.findings import Severity
from pristine.syntax.calls import BoundedCall, callee_of, has_unknown_argument
from pristine.syntax.parsing import ParsedFile, node_text

type Violation = tuple[Node, str, BoundedCall]

AXIOS = "axios"
AXIOS_PREFIX = "axios."
AXIOS_FIX = "set timeout in the config, or call an axios.create({ timeout }) instance"
AXIOS_DEFAULT_TIMEOUT = "axios.defaults.timeout"
AXIOS_CONFIG_POSITIONS = {"get": 1, "delete": 1, "head": 1, "options": 1, "post": 2, "put": 2, "patch": 2, "request": 0}
BROWSER_FRAMEWORKS = ("react", "react-dom", "preact", "vue", "svelte", "solid-js", "@angular/core")
JSX_KINDS = frozenset({"jsx_element", "jsx_self_closing_element", "jsx_fragment"})
COMMENT = "comment"
QUOTES = "'\"`"
BROWSER_ONLY_KEYS = frozenset({"credentials", "keepalive", "mode"})
SCRIPT_CALLS = {
    "fetch": BoundedCall("signal", 1, Severity.WARNING, "pass signal: AbortSignal.timeout(<ms>) in the options"),
    **{
        f"{AXIOS}.{method}": BoundedCall("timeout", position, Severity.WARNING, AXIOS_FIX)
        for method, position in AXIOS_CONFIG_POSITIONS.items()
    },
}


def _is_browser_module(module: str | None) -> bool:
    return module is not None and any(module == fw or module.startswith(f"{fw}/") for fw in BROWSER_FRAMEWORKS)


def _is_require_browser(call: Node) -> bool:
    if node_text(call.child_by_field_name("function")) != "require":
        return False
    args = call.child_by_field_name("arguments")
    return bool(args and args.named_children and _is_browser_module(string_content(args.named_children[0])))


def is_browser_code(parsed: ParsedFile) -> bool:
    first = next((child for child in parsed.root.named_children if child.type != COMMENT), None)
    directive = (
        first.named_children[0]
        if first is not None and first.type == "expression_statement" and first.named_children
        else None
    )
    if string_content(directive) == "use client" or any(kind in parsed.nodes_by_type for kind in JSX_KINDS):
        return True
    if any(
        _is_browser_module(string_content(node.child_by_field_name("source")))
        for node in parsed.nodes_of("import_statement")
    ):
        return True
    return "require" in parsed.text and any(_is_require_browser(call) for call in parsed.nodes_of("call_expression"))


def script_call(callee: str, arguments: list[Node]) -> BoundedCall | None:
    if callee == AXIOS:
        return BoundedCall("timeout", int(arguments[0].type != "object"), Severity.WARNING, AXIOS_FIX)
    return SCRIPT_CALLS.get(callee)


def lacks_bound(arguments: list[Node], call: BoundedCall) -> bool:
    position = call.position or 0
    config = arguments[position] if len(arguments) > position else None
    if config is None or config.type != "object":
        return config is None
    keys = {
        (node_text(child.child_by_field_name("key") or child) or "").strip(QUOTES)
        for child in config.named_children
        if child.type != COMMENT
    }
    return call.bound not in keys and not (BROWSER_ONLY_KEYS & keys) and not any(key.startswith("...") for key in keys)


def scan_script(parsed: ParsedFile) -> Iterator[Violation]:
    if is_browser_code(parsed):
        return
    has_axios_default = AXIOS_DEFAULT_TIMEOUT in parsed.text
    for node in parsed.nodes_of("call_expression"):
        callee = callee_of(node)
        if callee != AXIOS and callee not in SCRIPT_CALLS:
            continue
        if has_axios_default and (callee == AXIOS or callee.startswith(AXIOS_PREFIX)):
            continue
        args = node.child_by_field_name("arguments")
        if args is None:
            continue
        arguments = [arg for arg in args.named_children if arg.type != COMMENT]
        unknown_or_rel = (
            not arguments
            or has_unknown_argument(arguments)
            or (parsed.text_of(arguments[0]) or "").lstrip(QUOTES).startswith("/")
        )
        call = None if unknown_or_rel else script_call(callee, arguments)
        if call is not None and lacks_bound(arguments, call):
            yield node, callee, call
