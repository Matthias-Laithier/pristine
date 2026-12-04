import re

lazy from tree_sitter import Node

from pristine.reports.findings import Severity
from pristine.syntax.calls import UNKNOWN_ARGUMENT_KINDS, BoundedCall
from pristine.syntax.parsing import ParsedFile, node_text, typed_nodes

DOTTED_CALLEE = re.compile(r"[A-Za-z_][\w.]*(\(\)\.\w+)?")
KEYWORD_ARGUMENT_KIND = "keyword_argument"
IMPORT_KINDS = frozenset({"import_statement", "import_from_statement"})
TIMEOUT_FIX = "pass timeout=<seconds> sized to the operation's latency budget"
HTTP_METHODS = ("get", "post", "put", "patch", "delete", "head", "options", "request")
SUBPROCESS_FUNCTIONS = ("run", "call", "check_call", "check_output")
KEYWORD_TIMEOUT = BoundedCall("timeout", None, Severity.ERROR, TIMEOUT_FIX)
EXTERNAL_CALLS = {
    **{f"requests.{method}": KEYWORD_TIMEOUT for method in HTTP_METHODS},
    **{f"requests.Session().{method}": KEYWORD_TIMEOUT for method in HTTP_METHODS},
    **{f"subprocess.{function}": KEYWORD_TIMEOUT for function in SUBPROCESS_FUNCTIONS},
    "urllib.request.urlopen": BoundedCall("timeout", 2, Severity.ERROR, TIMEOUT_FIX),
    "socket.create_connection": BoundedCall("timeout", 1, Severity.ERROR, TIMEOUT_FIX),
    "smtplib.SMTP": BoundedCall("timeout", 3, Severity.ERROR, TIMEOUT_FIX),
    "smtplib.SMTP_SSL": BoundedCall("timeout", 3, Severity.ERROR, TIMEOUT_FIX),
}


def _compute_import_bindings(source: Node | ParsedFile) -> dict[str, str]:
    bindings: dict[str, str] = {}
    for node in typed_nodes(source, *IMPORT_KINDS):
        module = node.child_by_field_name("module_name")
        is_absolute_from = node.type == "import_from_statement" and module is not None and module.type == "dotted_name"
        prefix = f"{node_text(module)}." if is_absolute_from else ""
        names = node.children_by_field_name("name") if node.type == "import_statement" or is_absolute_from else []
        bindings.update(import_binding(name, prefix) for name in names)
    return bindings


def import_bindings(source: Node | ParsedFile) -> dict[str, str]:
    if isinstance(source, ParsedFile):
        return dict(source.shared(dict, _compute_import_bindings))
    return _compute_import_bindings(source)


def import_binding(name: Node, prefix: str) -> tuple[str, str]:
    alias = node_text(name.child_by_field_name("alias"))
    imported = node_text(name.child_by_field_name("name")) or node_text(name) or ""
    local = alias if alias is not None else (imported if prefix else imported.split(".")[0])
    return local, prefix + (imported if prefix or alias is not None else local)


def _compute_imported_names(source: Node | ParsedFile) -> frozenset[str]:
    imports = typed_nodes(source, *IMPORT_KINDS)
    names = (name for node in imports for name in node.children_by_field_name("name"))
    return frozenset(local_name(name) for name in names)


def imported_names(source: Node | ParsedFile) -> frozenset[str]:
    if isinstance(source, ParsedFile):
        return source.shared(frozenset, _compute_imported_names)
    return _compute_imported_names(source)


def local_name(name: Node) -> str:
    alias = name.child_by_field_name("alias")
    bound = alias if alias is not None else name.child_by_field_name("name") or name
    return (node_text(bound) or "").split(".")[0]


def qualified_callee(callee: str, bindings: dict[str, str]) -> str | None:
    head, dot, rest = callee.partition(".")
    base = bindings.get(head)
    if base is None or not DOTTED_CALLEE.fullmatch(callee):
        return None
    return base + dot + rest


def positional_arguments(arguments: list[Node]) -> list[Node]:
    return [argument for argument in arguments if argument.type != KEYWORD_ARGUMENT_KIND]


def keyword_values(arguments: list[Node]) -> dict[str, Node]:
    keywords = (argument for argument in arguments if argument.type == KEYWORD_ARGUMENT_KIND)
    return {
        node_text(keyword.child_by_field_name("name")) or "": keyword.child_by_field_name("value") or keyword
        for keyword in keywords
    }


def has_bound(arguments: list[Node], call: BoundedCall) -> bool:
    positional = 0
    unknown = False
    for argument in arguments:
        kind = argument.type
        if kind != KEYWORD_ARGUMENT_KIND:
            positional += 1
            unknown = unknown or kind in UNKNOWN_ARGUMENT_KINDS
            continue
        if node_text(argument.child_by_field_name("name")) == call.bound:
            value = argument.child_by_field_name("value") or argument
            return node_text(value) != "None"
    return (call.position is not None and positional > call.position) or unknown
