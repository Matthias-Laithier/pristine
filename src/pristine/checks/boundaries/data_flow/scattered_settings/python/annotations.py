import re

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.scattered_settings.rules import PY_ENV_PARAM_NAMES
from pristine.syntax.parsing import ParsedFile

ENV_MAPPING_BASES = frozenset({"Mapping", "MutableMapping", "dict", "Dict", "_Environ"})
WRAPPER_RE = re.compile(r"^(?:typing\.)?(Optional|Annotated|Union)\[(.+)\]$")
MAPPING_TYPE_ARITY = 2
NON_MAPPING_LITERALS = frozenset(
    {"string", "concatenated_string", "integer", "float", "true", "false", "list", "tuple", "set"}
)
ENV_NONE, ENV_INFERRED, ENV_PROVEN = 0, 1, 2


def py_non_comment_children(node: Node) -> list[Node]:
    return [c for c in node.named_children if c.type != "comment"]


def py_first_non_comment(node: Node) -> Node | None:
    return next((c for c in node.named_children if c.type != "comment"), None)


def unwrap_parens(node: Node | None) -> Node | None:
    while node is not None and node.type == "parenthesized_expression" and node.named_child_count:
        inner = py_first_non_comment(node)
        if inner is None:
            return node
        node = inner
    return node


def has_matching_outer_parens(text: str) -> bool:
    if len(text) < MAPPING_TYPE_ARITY or text[0] != "(" or text[-1] != ")":
        return False
    depth = 0
    for ch in text[:-1]:
        depth += (1 if ch in "[({" else -1) if ch in "[({])}" else 0
        if depth <= 0:
            return False
    return depth == 1


def _split_top_level(text: str, sep: str) -> list[str]:
    parts: list[str] = []
    depth, start = 0, 0
    for idx, ch in enumerate(text):
        if ch in "[({":
            depth += 1
        elif ch in "])}":
            depth -= 1
        elif ch == sep and depth == 0:
            parts.append(text[start:idx])
            start = idx + 1
    parts.append(text[start:])
    return parts


def _is_whole_quoted(text: str) -> bool:
    return len(text) >= MAPPING_TYPE_ARITY and text[0] == text[-1] and text[0] in "'\"" and text[0] not in text[1:-1]


def _unparen(text: str) -> str:
    while has_matching_outer_parens(text) or _is_whole_quoted(text):
        text = text[1:-1]
    return text


def _strip_none_union(text: str) -> str:
    non_none = [part for part in _split_top_level(text, "|") if part and _unparen(part) != "None"]
    return non_none[0] if len(non_none) == 1 else text


def _unwrap_wrapper(text: str) -> str:
    if (match := WRAPPER_RE.fullmatch(text)) is None:
        return text
    kind, inner = str(match.group(1)), str(match.group(2))
    if kind == "Optional":
        return inner
    parts = _split_top_level(inner, ",")
    if kind == "Annotated":
        return parts[0] if parts else text
    non_none = [part for part in parts if part and _unparen(part) != "None"]
    return non_none[0] if len(non_none) == 1 else text


def _strip_optional(text: str) -> str:
    compact = "".join(text.split())
    while True:
        unwrapped = _unwrap_wrapper(_strip_none_union(_unparen(compact)))
        if unwrapped == compact:
            return compact
        compact = unwrapped


def _parsed_mapping_base(text: str) -> tuple[str, str, str]:
    cleaned = _strip_optional(text)
    head, bracket, rest = cleaned.partition("[")
    return head.rsplit(".", 1)[-1], bracket, rest


def is_environ_type_annotation(text: str) -> bool:
    base, bracket, rest = _parsed_mapping_base(text)
    if base != "_Environ":
        return False
    return True if not bracket else (rest.endswith("]") and rest[:-1] in {"str", "bytes"})


def _splat_name(parsed: ParsedFile, node: Node) -> str | None:
    if (
        node.type in {"list_splat_pattern", "dictionary_splat_pattern"}
        and (first := py_first_non_comment(node)) is not None
    ):
        return parsed.text_of(first) if first.type == "identifier" else None
    return None


def _typed_param_info(parsed: ParsedFile, param: Node) -> tuple[str | None, str | None, Node | None]:
    first = py_first_non_comment(param)
    ann = parsed.text_of(param.child_by_field_name("type"))
    if first is None:
        return None, None, None
    if first.type == "identifier":
        return parsed.text_of(first), ann, None
    if first.type == "list_splat_pattern":
        return _splat_name(parsed, first), "tuple", None
    if first.type == "dictionary_splat_pattern":
        kw_ann = None if ann is not None and _strip_optional(ann) == "str" else "object"
        return _splat_name(parsed, first), kw_ann, None
    return None, None, None


def param_info(parsed: ParsedFile, param: Node) -> tuple[str | None, str | None, Node | None]:
    if param.type == "identifier":
        return parsed.text_of(param), None, None
    if param.type in {"default_parameter", "typed_default_parameter"}:
        return (
            parsed.text_of(param.child_by_field_name("name")),
            parsed.text_of(param.child_by_field_name("type")),
            param.child_by_field_name("value"),
        )
    if param.type == "typed_parameter":
        return _typed_param_info(parsed, param)
    if param.type == "list_splat_pattern":
        return _splat_name(parsed, param), "tuple", None
    if param.type == "dictionary_splat_pattern":
        return _splat_name(parsed, param), None, None
    return None, None, None


def is_env_mapping_annotation(text: str) -> bool:
    base, bracket, rest = _parsed_mapping_base(text)
    if base not in ENV_MAPPING_BASES:
        return False
    if not bracket:
        return True
    if not rest.endswith("]"):
        return False
    inner = rest[:-1]
    if base == "_Environ":
        return inner in {"str", "bytes"}
    parts = _split_top_level(inner, ",")
    return (
        len(parts) == MAPPING_TYPE_ARITY and _strip_optional(parts[0]) == "str" and _strip_optional(parts[1]) == "str"
    )


def is_non_mapping_literal(node: Node | None) -> bool:
    inner = unwrap_parens(node)
    return inner is not None and inner.type in NON_MAPPING_LITERALS


def param_env_level(
    name: str,
    ann: str | None,
    *,
    default_is_env: bool,
    is_lambda: bool,
    is_wsgi: bool,
) -> int:
    if default_is_env:
        return ENV_PROVEN
    if is_lambda or (is_wsgi and name in {"env", "environ"}):
        return ENV_NONE
    if ann is not None and is_environ_type_annotation(ann):
        return ENV_PROVEN
    if name in PY_ENV_PARAM_NAMES:
        if ann is None or is_env_mapping_annotation(ann):
            return ENV_INFERRED
        return ENV_NONE
    return ENV_NONE
