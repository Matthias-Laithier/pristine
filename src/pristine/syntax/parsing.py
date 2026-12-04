import io
import re
from collections.abc import Iterator
from itertools import accumulate, pairwise
lazy import tokenize

lazy from tree_sitter import Node

from pristine.services.grammars import parser_for
from pristine.syntax.nodes import (
    ASYNC_KINDS,
    COMMENT_KINDS,
    DOCSTRING_CONTAINERS,
    DOCUMENTATION_PREFIXES,
    FUNCTION_KINDS,
    CommentText,
    FunctionSpan,
    ParsedFile,
    is_first_docstring,
)

MODULE_WRAPPER_FIELDS = {"export_statement": "declaration", "decorated_definition": "definition"}
MODULE_EXPRESSION_KIND = "expression_statement"
ASYNC_KEYWORD = "async"
HOC_WRAPPERS = frozenset({"memo", "React.memo", "forwardRef", "React.forwardRef"})
JSX_KINDS = frozenset({"jsx_element", "jsx_self_closing_element", "jsx_fragment"})
_LAZY_KEYWORD = "lazy"
_LAZY_IMPORT_KEYWORDS = frozenset({("lazy", keyword) for keyword in ("import", "from")})
_LAZY_IMPORT_PATTERN = re.compile(r"\blazy\s+(?:import|from)\b")
_PYTHON = "python"


def line_of(node: Node) -> int:
    return node.start_point.row + 1


def root_of(source: Node | ParsedFile) -> Node:
    return source.root if isinstance(source, ParsedFile) else source


def all_nodes(source: Node | ParsedFile) -> Iterator[Node]:
    return iter(source.nodes) if isinstance(source, ParsedFile) else subtree_nodes(source)


def typed_nodes(source: Node | ParsedFile, *kinds: str) -> Iterator[Node]:
    if isinstance(source, ParsedFile):
        return iter(source.nodes_of(*kinds))
    return (node for node in subtree_nodes(source) if node.type in kinds)


def subtree_nodes(source: Node) -> Iterator[Node]:
    pending = [source]
    pop, append, extend = pending.pop, pending.append, pending.extend
    while pending:
        node = pop()
        yield node
        count = node.named_child_count
        if count == 1 and (child := node.named_child(0)) is not None:
            append(child)
        elif count > 1:
            children = node.named_children
            children.reverse()
            extend(children)


def unwrapped(node: Node) -> Node:
    inner = node.child_by_field_name(MODULE_WRAPPER_FIELDS.get(node.type, ""))
    return node if inner is None else unwrapped(inner)


def module_statements(root: Node) -> Iterator[Node]:
    for statement in map(unwrapped, root.named_children):
        yield from statement.named_children if statement.type == MODULE_EXPRESSION_KIND else [statement]


def node_text(node: Node | None) -> str | None:
    raw = None if node is None else node.text
    return None if raw is None else raw.decode(errors="replace")


def compact_text(node: Node | None) -> str:
    text = node_text(node) or ""
    return "".join(text.split()) if (" " in text or "\n" in text or "\t" in text or "\r" in text) else text


def function_name(node: Node) -> str:
    own = node_text(node.child_by_field_name("name"))
    holder = None if node.parent is None else node_text(node.parent.child_by_field_name("name"))
    return own or holder or "<anonymous>"


def is_async(node: Node) -> bool:
    return node.type in ASYNC_KINDS and node.children[0].type == ASYNC_KEYWORD


def is_docstring(node: Node) -> bool:
    parent = node.parent if is_first_docstring(node) else None
    return parent is not None and parent.type in DOCSTRING_CONTAINERS and parent.named_child(0) == node


def _lazy_keyword_positions(text: str) -> list[int]:
    statement_starts = frozenset({tokenize.NEWLINE, tokenize.NL, tokenize.INDENT, tokenize.DEDENT})
    with io.StringIO(text) as source:
        tokens = list(tokenize.generate_tokens(source.readline))
    matches = [
        token.start
        for index, (token, following) in enumerate(pairwise(tokens))
        if token.type == following.type == tokenize.NAME
        and (token.string, following.string) in _LAZY_IMPORT_KEYWORDS
        and (index == 0 or tokens[index - 1].type in statement_starts or tokens[index - 1].string == ";")
    ]
    starts = [0, *accumulate(len(line) for line in text.splitlines(keepends=True))] if matches else []
    return [starts[row - 1] + col for row, col in matches]


def _parser_bytes(text: str, language: str, source_bytes: bytes | None) -> bytes:
    if language != _PYTHON or _LAZY_IMPORT_PATTERN.search(text) is None:
        return source_bytes if source_bytes is not None else text.encode()
    try:
        positions = _lazy_keyword_positions(text)
    except tokenize.TokenError, IndentationError:
        positions = []
    if not positions:
        return source_bytes if source_bytes is not None else text.encode()
    width, blank, cursor, parts = len(_LAZY_KEYWORD), " " * len(_LAZY_KEYWORD), 0, []
    for position in positions:
        parts.extend((text[cursor:position], blank))
        cursor = position + width
    return "".join((*parts, text[cursor:])).encode()


def function_span(node: Node) -> FunctionSpan:
    return FunctionSpan(function_name(node), line_of(node), node.end_point.row + 1)


def comment_text(node: Node) -> CommentText:
    text = node_text(node) or ""
    is_documentation = node.type not in COMMENT_KINDS or text.lstrip().startswith(DOCUMENTATION_PREFIXES)
    return CommentText(line_of(node), text, is_documentation)


def parse_file(path: str, text: str, language: str, source_bytes: bytes | None = None) -> ParsedFile:
    tree = parser_for(language).parse(_parser_bytes(text, language, source_bytes))
    parsed = ParsedFile(path, language, text, tree)
    if not tree.root_node.has_error:
        _ = parsed.nodes_by_type
    return parsed


def _hoc_call_parent(holder: Node) -> Node | None:
    if holder.type != "arguments" or holder.parent is None or holder.parent.type != "call_expression":
        return None
    callee = node_text(holder.parent.child_by_field_name("function"))
    return holder.parent.parent if callee in HOC_WRAPPERS else None


def _unwrap_hoc_holder(node: Node) -> Node | None:
    holder = node.parent
    while holder is not None:
        wrapped = holder.parent if holder.type == "parenthesized_expression" else _hoc_call_parent(holder)
        if wrapped is None:
            return holder
        holder = wrapped
    return None


def script_function_name(node: Node) -> str | None:
    if (
        node.type in {"function_declaration", "function_expression"}
        and (declared := node_text(node.child_by_field_name("name"))) is not None
    ):
        return declared
    holder = _unwrap_hoc_holder(node)
    target = holder.child_by_field_name("name") if holder is not None and holder.type == "variable_declarator" else None
    return node_text(target) if target is not None and target.type == "identifier" else None


def owned_nodes(scope: Node, stop_kinds: frozenset[str]) -> Iterator[Node]:
    pending = list(reversed(scope.named_children)) if scope.named_child_count else []
    while pending:
        current = pending.pop()
        if current.type in stop_kinds:
            continue
        yield current
        if current.named_child_count:
            pending.extend(reversed(current.named_children))


def returns_jsx(function: Node) -> bool:
    body = function.child_by_field_name("body")
    pending = [] if body is None else [body]
    while pending:
        current = pending.pop()
        if current.type in JSX_KINDS:
            return True
        if (current == body or current.type not in FUNCTION_KINDS) and current.named_child_count:
            pending.extend(current.named_children)
    return False
