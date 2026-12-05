from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.syntax.parsing import ParsedFile

BASE_SECRET_WORDS = (
    "password",
    "passwd",
    "secret",
    "api_key",
    "access_token",
    "refresh_token",
    "auth_token",
    "id_token",
    "private_key",
    "client_secret",
    "bearer_token",
    "signing_secret",
    "webhook_secret",
    "authorization",
)
SECRET_WORDS = frozenset({*BASE_SECRET_WORDS, *(word.replace("_", "") for word in BASE_SECRET_WORDS)})
UNDERSCORE_SECRET_SUFFIXES = tuple(f"_{word}" for word in SECRET_WORDS)
CAMEL_SECRET_SUFFIXES = tuple("".join(part.capitalize() for part in word.split("_")) for word in BASE_SECRET_WORDS)
SAFE_SNAKE_PREFIXES = ("has_", "is_", "redact_", "mask_", "sanitize_", "scrub_", "hash_")
SAFE_CAMEL_PREFIXES = ("has", "is", "redact", "mask", "sanitize", "scrub", "hash")
SAFE_WRAPPERS = frozenset({"len", "bool", "type", "Boolean"})
SAFE_METADATA_ATTRS = frozenset({"name", "id", "arn", "key_id", "keyId", "length"})
DEFERRED_KINDS = frozenset(
    {"lambda", "arrow_function", "function_expression", "function_declaration", "function_definition"}
)
SAFE_COMPARISON_OPS = frozenset({"in", "not in", "is", "is not"})
ENV_DUMP_METHODS = frozenset({"copy", "items", "values", "toString", "valueOf"})


def fast_callee(parsed: ParsedFile, call: Node) -> str:
    text = parsed.text_of(call.child_by_field_name("function")) or ""
    return "".join(text.split()) if (" " in text or "\n" in text or "\t" in text or "\r" in text) else text


def _has_safe_prefix(name: str) -> bool:
    if name.lower().startswith(SAFE_SNAKE_PREFIXES):
        return True
    return any(
        name.startswith(prefix) and len(name) > len(prefix) and name[len(prefix)].isupper()
        for prefix in SAFE_CAMEL_PREFIXES
    )


def is_secret_identifier(name: str) -> bool:
    if not name or _has_safe_prefix(name):
        return False
    lowered = name.lower()
    return (
        lowered in SECRET_WORDS or lowered.endswith(UNDERSCORE_SECRET_SUFFIXES) or name.endswith(CAMEL_SECRET_SUFFIXES)
    )


def _is_safe_expr(parsed: ParsedFile, node: Node) -> bool:
    if node.type in DEFERRED_KINDS:
        return True
    if node.type in {"call", "call_expression"}:
        tail = fast_callee(parsed, node).rsplit(".", 1)[-1]
        return tail in SAFE_WRAPPERS or _has_safe_prefix(tail)
    if node.type == "unary_expression":
        return bool(node.children) and parsed.text_of(node.children[0]) == "typeof"
    if node.type == "comparison_operator":
        return any(not c.is_named and c.type in SAFE_COMPARISON_OPS for c in node.children)
    if node.type in {"attribute", "member_expression"}:
        field = "attribute" if node.type == "attribute" else "property"
        return (parsed.text_of(node.child_by_field_name(field)) or "") in SAFE_METADATA_ATTRS
    return False


def string_literal(parsed: ParsedFile, node: Node | None) -> str | None:
    if node is None or node.type != "string" or any(c.type == "interpolation" for c in node.named_children):
        return None
    return (parsed.text_of(node) or "").strip("'\"")


def iter_arg_values(parsed: ParsedFile, arguments: Node) -> Iterator[Node]:
    pending = list(reversed(arguments.named_children))
    while pending:
        current = pending.pop()
        if _is_safe_expr(parsed, current):
            continue
        if current.type in {"keyword_argument", "pair"}:
            value = current.child_by_field_name("value")
            pending.extend(() if value is None else (value,))
            continue
        yield current
        pending.extend(reversed(current.named_children))


def is_env_dump(
    parsed: ParsedFile, node: Node, env_name: str, member_kind: str, subscript_kind: str, field_name: str
) -> bool:
    if parsed.text_of(node) != env_name:
        return False
    parent = node.parent
    if parent is None or parent.type not in {member_kind, subscript_kind}:
        return True
    return (
        parent.type == member_kind
        and (parsed.text_of(parent.child_by_field_name(field_name)) or "") in ENV_DUMP_METHODS
    )


def env_key_secret(parsed: ParsedFile, node: Node, key_node: Node | None) -> str | None:
    key = string_literal(parsed, key_node)
    return (parsed.text_of(node) or key) if key is not None and is_secret_identifier(key) else None
