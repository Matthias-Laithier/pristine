import struct
from collections.abc import Callable
from typing import NamedTuple

lazy from tree_sitter import Language

from pristine.syntax.nodes import FUNCTION_KINDS, SyntaxNode
lazy from pristine.services.grammars import parser_for
lazy from pristine.syntax.python_scopes import own_nodes

MINIMUM_STATEMENTS = 6
SCRIPT_FUNCTIONS = FUNCTION_KINDS | {"generator_function"}
OWN_BOUNDARIES = FUNCTION_KINDS | {"class_declaration", "class"}
STATEMENTS = frozenset({"lexical_declaration", "variable_declaration"})
IGNORED = frozenset({"comment", ";"})
_LEN_LIMIT = 512
_LEN_TAGS = tuple(b":" + i.to_bytes(4, "big") for i in range(_LEN_LIMIT))
_PACK_U32 = struct.Struct(">I").pack
_FIXED_NAMED = frozenset({"true", "false", "null", "this", "super"})
_PURE_NAMED_LEAVES = frozenset(
    {"identifier", "property_identifier", "number", "type_identifier", "shorthand_property_identifier"}
    | {"shorthand_property_identifier_pattern", "string_fragment", "jsx_text", "private_property_identifier"}
    | {"statement_identifier", "escape_sequence", "regex_pattern", "regex_flags"}
)
_STMT_CONTAINERS = frozenset(
    {"statement_block", "if_statement", "else_clause", "for_statement", "for_in_statement", "while_statement"}
    | {"do_statement", "try_statement", "catch_clause", "finally_clause", "switch_statement", "switch_body"}
    | {"switch_case", "switch_default", "with_statement", "labeled_statement", "export_statement"}
    | {"namespace_declaration", "internal_module", "module"}
)


class ShapeTable(NamedTuple):
    fixed: tuple[bytes | None, ...]
    leaf: tuple[bytes | None, ...]
    branch: tuple[bytes | None, ...]
    is_stmt: tuple[bool, ...]
    is_container: tuple[bool, ...]
    stmt_block_id: int
    stmt_tag: bytes


_TABLES: dict[str, ShapeTable] = {}


def _is_fixed_unnamed(language: Language, kid: int, kind: str) -> bool:
    fixed = not language.node_kind_is_named(kid) and language.node_kind_is_visible(kid)
    return fixed and not kind.startswith("_") and " " not in kind and kind != "end"


def _classify_kind(language: Language, kid: int, kind: str) -> tuple[bytes | None, bytes | None, bytes | None]:
    if kind in IGNORED:
        return None, None, None
    tb = kind.encode()
    tag = b"(" + tb + b"\x00"
    if _is_fixed_unnamed(language, kid, kind) or kind in _FIXED_NAMED:
        n = len(tb)
        return tag + (_LEN_TAGS[n] if n < _LEN_LIMIT else b":" + _PACK_U32(n)) + tb + b")", None, None
    return (None, tag, None) if kind in _PURE_NAMED_LEAVES else (None, None, tag)


def _build_table(language_name: str) -> ShapeTable:
    language = parser_for(language_name).language
    if language is None:
        raise RuntimeError(f"parser for {language_name} has no language attached")
    count = language.node_kind_count
    fixed: list[bytes | None] = [None] * count
    leaf: list[bytes | None] = [None] * count
    branch: list[bytes | None] = [None] * count
    is_stmt, is_container = [False] * count, [False] * count
    for kid in range(count):
        if (kind := language.node_kind_for_id(kid)) is None:
            continue
        is_stmt[kid] = kind.endswith("_statement") or kind in STATEMENTS
        is_container[kid] = kind in _STMT_CONTAINERS
        fixed[kid], leaf[kid], branch[kid] = _classify_kind(language, kid, kind)
    named = True
    stmt_block_id = language.id_for_node_kind("statement_block", named)
    block_id = -1 if stmt_block_id is None else stmt_block_id
    stmt_tag = (branch[block_id] if block_id >= 0 else None) or b"(statement_block\x00"
    return ShapeTable(tuple(fixed), tuple(leaf), tuple(branch), tuple(is_stmt), tuple(is_container), block_id, stmt_tag)


def table_for(language: str) -> ShapeTable:
    if (table := _TABLES.get(language)) is None:
        table = _TABLES[language] = _build_table(language)
    return table


def _append_raw(node: SyntaxNode, content: bytes, parts: list[bytes]) -> None:
    s, e = node.start_byte, node.end_byte
    n = e - s
    parts.extend((_LEN_TAGS[n] if n < _LEN_LIMIT else b":" + _PACK_U32(n), content[s:e]))


def _serialize_branch(
    node: SyntaxNode, tag: bytes, content: bytes, table: ShapeTable, parts: list[bytes], memo: dict[int, bytes]
) -> None:
    if memo and tag is table.stmt_tag and (cached := memo.get(node.id)) is not None:
        parts.append(cached)
        return
    if not (children := node.children):
        parts.append(tag)
        _append_raw(node, content, parts)
        parts.append(b")")
        return
    append = parts.append
    append(tag)
    mark = len(parts)
    fixed, leaf, branch = table.fixed, table.leaf, table.branch
    for child in children:
        ck = child.kind_id
        if (f := fixed[ck]) is not None:
            append(f)
        elif (lt := leaf[ck]) is not None:
            s, e = child.start_byte, child.end_byte
            n = e - s
            parts.extend((lt, _LEN_TAGS[n] if n < _LEN_LIMIT else b":" + _PACK_U32(n), content[s:e], b")"))
        elif (cbt := branch[ck]) is not None:
            _serialize_branch(child, cbt, content, table, parts, memo)
    if len(parts) == mark:
        _append_raw(node, content, parts)
    append(b")")


def serialize_iterative(root: SyntaxNode, content: bytes) -> bytes:
    parts: list[bytes] = []
    append = parts.append
    stack: list[SyntaxNode | None] = [root]
    pop, push, extend = stack.pop, stack.append, stack.extend
    while stack:
        if (node := pop()) is None:
            append(b")")
            continue
        append(b"(" + node.type.encode() + b"\x00")
        kept = [c for c in node.children if c.type not in IGNORED] if node.child_count else []
        if kept:
            push(None)
            kept.reverse()
            extend(kept)
        else:
            _append_raw(node, content, parts)
            append(b")")
    return b"".join(parts)


def serialize_body(body: SyntaxNode, content: bytes, table: ShapeTable, memo: dict[int, bytes]) -> bytes:
    parts: list[bytes] = []
    try:
        _serialize_branch(body, table.stmt_tag, content, table, parts, memo)
        return b"".join(parts)
    except RecursionError:
        return serialize_iterative(body, content)


def long_script_body_full(body: SyntaxNode) -> bool:
    count = 0
    for node in own_nodes(body, OWN_BOUNDARIES):
        if not node.type.endswith("_statement") and node.type not in STATEMENTS:
            continue
        count += 1
        if count == MINIMUM_STATEMENTS:
            return True
    return False


def _step_children(
    children: list[SyntaxNode],
    is_stmt: tuple[bool, ...],
    is_container: tuple[bool, ...],
    push: Callable[[SyntaxNode], None],
) -> int:
    count = 0
    for child in children:
        kid = child.kind_id
        if is_stmt[kid]:
            count += 1
        if is_container[kid]:
            push(child)
    return count


def long_with_table(body: SyntaxNode, table: ShapeTable) -> bool:
    is_stmt, is_container = table.is_stmt, table.is_container
    count, pending = 0, [body]
    pop, push = pending.pop, pending.append
    while pending:
        count += _step_children(pop().named_children, is_stmt, is_container, push)
        if count >= MINIMUM_STATEMENTS:
            return True
    return False
