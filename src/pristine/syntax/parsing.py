import io
import re
import tokenize
from collections.abc import Iterator
from itertools import pairwise

lazy from tree_sitter import Node

from pristine.services.grammars import parser_for
from pristine.syntax.nodes import (
    ASYNC_KINDS,
    COMMENT_KINDS,
    DOCSTRING_CONTAINERS,
    DOCSTRING_LANGUAGES,
    DOCUMENTATION_PREFIXES,
    FUNCTION_KINDS,
    CommentText,
    FunctionSpan,
    ParsedFile,
)

MODULE_WRAPPER_FIELDS = {"export_statement": "declaration", "decorated_definition": "definition"}
MODULE_EXPRESSION_KIND = "expression_statement"
ASYNC_KEYWORD = "async"
HOC_WRAPPERS = frozenset({"memo", "React.memo", "forwardRef", "React.forwardRef"})
JSX_KINDS = frozenset({"jsx_element", "jsx_self_closing_element", "jsx_fragment"})
_LAZY_KEYWORD = "lazy"
_LAZY_IMPORT_KEYWORDS = frozenset({("lazy", keyword) for keyword in ("import", "from")})
_LAZY_IMPORT_PATTERN = re.compile(r"\blazy\s+(?:import|from)\b")
_STATEMENT_START_TOKENS = frozenset({tokenize.NEWLINE, tokenize.NL, tokenize.INDENT, tokenize.DEDENT})
_PYTHON = "python"


def line_of(node: Node) -> int:
    return node.start_point.row + 1


def root_of(source: Node | ParsedFile) -> Node:
    return source.root if isinstance(source, ParsedFile) else source


def all_nodes(source: Node | ParsedFile) -> Iterator[Node]:
    if isinstance(source, ParsedFile):
        return iter(source.nodes)
    return subtree_nodes(source)


def typed_nodes(source: Node | ParsedFile, *kinds: str) -> Iterator[Node]:
    if isinstance(source, ParsedFile):
        return iter(source.nodes_of(*kinds))
    return (node for node in subtree_nodes(source) if node.type in kinds)


def subtree_nodes(source: Node) -> Iterator[Node]:
    pending = [source]
    while pending:
        node = pending.pop()
        yield node
        pending.extend(reversed(node.named_children))


def unwrapped(node: Node) -> Node:
    inner = node.child_by_field_name(MODULE_WRAPPER_FIELDS.get(node.type, ""))
    return node if inner is None else unwrapped(inner)


def module_statements(root: Node) -> Iterator[Node]:
    for statement in map(unwrapped, root.named_children):
        yield from statement.named_children if statement.type == MODULE_EXPRESSION_KIND else [statement]


def node_text(node: Node | None) -> str | None:
    if node is None or node.text is None:
        return None
    return node.text.decode(errors="replace")


def function_name(node: Node) -> str:
    holder = node.parent
    own_name = node_text(node.child_by_field_name("name"))
    holder_name = None if holder is None else node_text(holder.child_by_field_name("name"))
    return own_name or holder_name or "<anonymous>"


def is_async(node: Node) -> bool:
    return node.type in ASYNC_KINDS and node.children[0].type == ASYNC_KEYWORD


def is_docstring(node: Node) -> bool:
    parent = node.parent
    if parent is None or parent.type not in DOCSTRING_CONTAINERS or parent.named_child(0) != node:
        return False
    if node.type == "string":
        return True
    return node.type == "expression_statement" and [child.type for child in node.named_children] == ["string"]


def _lazy_keyword_positions(text: str) -> list[int]:
    starts = [0, *(index + 1 for index, character in enumerate(text) if character == "\n")]
    with io.StringIO(text) as source:
        tokens = list(tokenize.generate_tokens(source.readline))
    return [
        starts[token.start[0] - 1] + token.start[1]
        for index, (token, following) in enumerate(pairwise(tokens))
        if token.type == following.type == tokenize.NAME
        and (token.string, following.string) in _LAZY_IMPORT_KEYWORDS
        and (index == 0 or tokens[index - 1].type in _STATEMENT_START_TOKENS or tokens[index - 1].string == ";")
    ]


def _parser_text(text: str, language: str) -> str:
    if language != _PYTHON or _LAZY_IMPORT_PATTERN.search(text) is None:
        return text
    try:
        positions = _lazy_keyword_positions(text)
    except tokenize.TokenError, IndentationError:
        return text
    if not positions:
        return text
    characters = list(text)
    for position in positions:
        characters[position : position + len(_LAZY_KEYWORD)] = " " * len(_LAZY_KEYWORD)
    return "".join(characters)


def comment_text(node: Node) -> CommentText:
    text = node_text(node) or ""
    is_documentation = node.type not in COMMENT_KINDS or text.lstrip().startswith(DOCUMENTATION_PREFIXES)
    return CommentText(line_of(node), text, is_documentation)


def parse_file(path: str, text: str, language: str) -> ParsedFile:
    tree = parser_for(language).parse(_parser_text(text, language).encode())
    nodes = tuple(all_nodes(tree.root_node))
    functions = [
        FunctionSpan(function_name(node), line_of(node), node.end_point.row + 1)
        for node in nodes
        if node.type in FUNCTION_KINDS
    ]
    has_docstrings = language in DOCSTRING_LANGUAGES
    comments = [
        comment_text(node) for node in nodes if node.type in COMMENT_KINDS or (has_docstrings and is_docstring(node))
    ]
    return ParsedFile(path, language, text, tree, nodes, functions, sorted(comments, key=lambda comment: comment.line))


def _hoc_call_parent(holder: Node) -> Node | None:
    if holder.type != "arguments" or holder.parent is None or holder.parent.type != "call_expression":
        return None
    callee = node_text(holder.parent.child_by_field_name("function"))
    return holder.parent.parent if callee in HOC_WRAPPERS else None


def _unwrap_hoc_holder(node: Node) -> Node | None:
    holder = node.parent
    while holder is not None:
        if holder.type == "parenthesized_expression":
            holder = holder.parent
        elif (wrapped := _hoc_call_parent(holder)) is not None:
            holder = wrapped
        else:
            return holder
    return None


def script_function_name(node: Node) -> str | None:
    if node.type in {"function_declaration", "function_expression"}:
        declared = node_text(node.child_by_field_name("name"))
        if declared is not None:
            return declared
    holder = _unwrap_hoc_holder(node)
    if holder is not None and holder.type == "variable_declarator":
        target = holder.child_by_field_name("name")
        return node_text(target) if target is not None and target.type == "identifier" else None
    return None


def owned_nodes(scope: Node, stop_kinds: frozenset[str]) -> Iterator[Node]:
    pending = list(reversed(scope.named_children))
    while pending:
        current = pending.pop()
        if current.type in stop_kinds:
            continue
        yield current
        pending.extend(reversed(current.named_children))


def returns_jsx(function: Node) -> bool:
    body = function.child_by_field_name("body")
    if body is None:
        return False
    pending = [body]
    while pending:
        current = pending.pop()
        if current.type in JSX_KINDS:
            return True
        if current != body and current.type in FUNCTION_KINDS:
            continue
        pending.extend(current.named_children)
    return False
