import re
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.injection.python.flow import assigned_values, flow_cache
from pristine.checks.boundaries.data_flow.injection.python.values import is_trusted
from pristine.syntax.parsing import ParsedFile
from pristine.syntax.python_calls import keyword_values, positional_arguments
from pristine.syntax.python_scopes import enclosing_scope
from pristine.syntax.python_strings import STRING_KINDS, built_string

SQL_START = re.compile(r"\s*(?:--[^\n]*\n\s*)*(SELECT|INSERT|UPDATE|DELETE|WITH|CREATE|DROP|ALTER)\b", re.IGNORECASE)
SQL_FUNCTIONS = frozenset(
    {
        "execute",
        "executemany",
        "executescript",
        "fetch",
        "fetchrow",
        "fetchval",
        "fetch_all",
        "fetch_one",
        "text",
        "raw",
    }
)
SQL_SUFFIXES, SQL_TEXT_MARKERS = tuple(SQL_FUNCTIONS), ("execute", "fetch", "text", "raw")
SQL_KWARGS = ("sql", "statement", "query")
SQL_FIX = "pass values as bound parameters, and map identifiers through a fixed literal mapping"


def is_built_sql(parsed: ParsedFile, node: Node) -> bool:
    built = built_string(node)
    if built is None or built.template.type not in STRING_KINDS:
        return False
    tmpl = built.template
    head = tmpl.named_children[0] if tmpl.type == "concatenated_string" and tmpl.named_children else tmpl
    parts = head.named_children if head.type == "string" else []
    lead = parsed.text_of(parts[1]) or "" if len(parts) > 1 and parts[1].type == "string_content" else ""
    if SQL_START.match(lead) is None:
        return False
    return not all(is_trusted(value, flow_cache(parsed), context="sql") for value in built.values)


def _sql_target_arg(args_node: Node | None) -> Node | None:
    if args_node is None:
        return None
    args = args_node.named_children
    if pos := positional_arguments(args):
        return pos[0]
    kw = keyword_values(args)
    return next((kw[name] for name in SQL_KWARGS if name in kw), None)


def _is_dynamic_sql_arg(parsed: ParsedFile, arg: Node) -> bool:
    if is_built_sql(parsed, arg):
        return True
    if arg.type != "identifier":
        return False
    name = parsed.text_of(arg) or ""
    if not name:
        return False
    values = assigned_values(enclosing_scope(arg), name, arg, flow_cache(parsed))
    return any(is_built_sql(parsed, value) for value in values)


def scan_sql(parsed: ParsedFile) -> Iterator[tuple[Node, str]]:
    by_type, text = parsed.nodes_by_type, parsed.text
    if "string" not in by_type or not any(marker in text for marker in SQL_TEXT_MARKERS):
        return
    if "interpolation" not in by_type and "binary_operator" not in by_type and ".format" not in text:
        return
    is_ascii, endswith, text_of = parsed.is_ascii, text.endswith, parsed.text_of
    for node in by_type.get("call", ()):
        if not node.named_child_count:
            continue
        fn = node.named_child(0)
        if is_ascii and not endswith(SQL_SUFFIXES, fn.start_byte, fn.end_byte):
            continue
        tail = fn.child_by_field_name("attribute") if fn.type == "attribute" else fn
        if text_of(tail) not in SQL_FUNCTIONS:
            continue
        raw = text_of(fn) or ""
        callee = "".join(raw.split()) if (" " in raw or "\n" in raw or "\t" in raw or "\r" in raw) else raw
        arg = _sql_target_arg(node.child_by_field_name("arguments"))
        if callee.rsplit(".", 1)[-1] in SQL_FUNCTIONS and arg is not None and _is_dynamic_sql_arg(parsed, arg):
            yield node, f"'{callee}' receives SQL built from non-literal values; {SQL_FIX}"
