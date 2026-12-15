import re

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.scattered_settings.script_sources import (
    script_string_literal,
    unwrap_expr,
)
from pristine.syntax.parsing import ParsedFile, node_text
from pristine.syntax.python_scopes import ancestors

PROCESS_ENV_TYPES = frozenset({"NodeJS.ProcessEnv", "ProcessEnv"})
RECORD_WRAPPER_RE = re.compile(r"^(?:Partial|Readonly|Required)<(.+)>$")
RECORD_RE = re.compile(r"^(?:Record|Map|ReadonlyMap)<string,(.+)>$")
INDEX_SIG_RE = re.compile(r"^\{(?:readonly)?\[[^:\]]+:string\]:([^;}]+);?\}$")
STRING_VAL_TOKENS = frozenset({"string", "undefined", "null"})
NULLISH_TYPES = frozenset({"undefined", "null"})
SCRIPT_ASSIGN_KINDS = frozenset({"assignment_expression", "augmented_assignment_expression"})
WRITE_PATTERN_KINDS = frozenset(
    {
        "pair_pattern",
        "object_pattern",
        "array_pattern",
        "assignment_pattern",
        "rest_pattern",
        "parenthesized_expression",
    }
)
INFERRED_CALLBACK_METHODS = frozenset(
    {"refine", "superRefine", "transform", "check", "then", "catch", "from", "groupBy", "on", "once", "subscribe"}
    | {"map", "filter", "find", "findIndex", "findLast", "findLastIndex", "some", "every", "forEach", "flatMap"}
    | {"reduce", "reduceRight", "sort", "toSorted"}
)
MIN_PARENS_LEN = 2


def _delta_depth(text: str, idx: int, ch: str) -> int:
    if ch in "<{[(":
        return 1
    if ch in ">}])" and not (ch == ">" and idx > 0 and text[idx - 1] == "="):
        return -1
    return 0


def _has_matching_outer_parens(text: str) -> bool:
    if len(text) < MIN_PARENS_LEN or text[0] != "(" or text[-1] != ")":
        return False
    depth = 0
    for idx, ch in enumerate(text[:-1]):
        depth += _delta_depth(text, idx, ch)
        if depth <= 0:
            return False
    return depth == 1


def _unparen(text: str) -> str:
    while _has_matching_outer_parens(text):
        text = text[1:-1]
    return text


def _strip_nullish_union(text: str) -> str:
    parts: list[str] = []
    depth, start = 0, 0
    for idx, ch in enumerate(text):
        depth += _delta_depth(text, idx, ch)
        if ch == "|" and depth == 0:
            parts.append(text[start:idx])
            start = idx + 1
    parts.append(text[start:])
    non_null = [part for part in parts if part and _unparen(part) not in NULLISH_TYPES]
    return non_null[0] if len(non_null) == 1 else text


def _unwrap_ts_type(raw: str) -> str:
    compact = "".join(raw.lstrip(":").split())
    while True:
        unwrapped = _strip_nullish_union(_unparen(compact))
        if (match := RECORD_WRAPPER_RE.fullmatch(unwrapped)) is not None:
            unwrapped = str(match.group(1))
        if unwrapped == compact:
            return compact
        compact = unwrapped


def _is_string_union(text: str) -> bool:
    parts = [_unparen(part) for part in _unparen(text).split("|") if part]
    return bool(parts) and "string" in parts and all(part in STRING_VAL_TOKENS for part in parts)


def is_process_env_type(raw: str | None) -> bool:
    return raw is not None and _unwrap_ts_type(raw) in PROCESS_ENV_TYPES


def is_js_env_annotation(raw: str) -> bool:
    compact = _unwrap_ts_type(raw)
    if compact in PROCESS_ENV_TYPES:
        return True
    if (record := RECORD_RE.fullmatch(compact)) is not None:
        return _is_string_union(str(record.group(1)))
    if (index_sig := INDEX_SIG_RE.fullmatch(compact)) is not None:
        return _is_string_union(str(index_sig.group(1)))
    return False


def is_inferred_callback(parsed: ParsedFile, fn: Node) -> bool:
    args = fn.parent
    if args is None or args.type != "arguments" or args.parent is None or args.parent.type != "call_expression":
        return False
    callee = args.parent.child_by_field_name("function")
    if callee is None or callee.type != "member_expression":
        return False
    return (parsed.text_of(callee.child_by_field_name("property")) or "") in INFERRED_CALLBACK_METHODS


def _is_script_write(node: Node) -> bool:
    unwrapped = node
    while (p := unwrapped.parent) is not None and p.type == "parenthesized_expression":
        unwrapped = p
    if p is not None and (
        p.type == "update_expression"
        or (p.type == "unary_expression" and node_text(p.child_by_field_name("operator")) == "delete")
    ):
        return True
    current = node
    while (anc := current.parent) is not None and anc.type in WRITE_PATTERN_KINDS:
        if anc.type == "assignment_pattern" and anc.child_by_field_name("left") != current:
            return False
        current = anc
    return anc is not None and anc.type in SCRIPT_ASSIGN_KINDS and anc.child_by_field_name("left") == current


def _is_method_callee(node: Node) -> bool:
    return (
        node.type == "member_expression"
        and node.parent is not None
        and node.parent.type == "call_expression"
        and node.parent.child_by_field_name("function") == node
    )


def is_in_type_query(node: Node) -> bool:
    return any(anc.type == "type_query" for anc in ancestors(node))


def member_or_subscript_key(
    node: Node, constants: dict[str, str] | None = None, *, is_shadowed_key: bool = False
) -> tuple[Node, str] | None:
    if _is_script_write(node) or _is_method_callee(node) or is_in_type_query(node):
        return None
    obj = unwrap_expr(node.child_by_field_name("object"))
    if obj is None:
        return None
    key = node.child_by_field_name("property") or node.child_by_field_name("index")
    if node.type == "member_expression":
        name = node_text(key)
    else:
        unwrapped_key = unwrap_expr(key)
        name = script_string_literal(unwrapped_key)
        if (
            name is None
            and not is_shadowed_key
            and constants is not None
            and unwrapped_key is not None
            and unwrapped_key.type == "identifier"
        ):
            name = constants.get(node_text(unwrapped_key) or "")
    return None if name is None else (obj, name)
