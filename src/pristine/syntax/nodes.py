from collections import defaultdict
from collections.abc import Callable
from dataclasses import dataclass, field
from functools import cached_property
from itertools import chain
from pathlib import PurePath

lazy from tree_sitter import Node, Tree

from pristine.files.path_roles import is_test_path

type SyntaxNode = Node
type SyntaxTree = Tree

IF_KINDS = frozenset({"if_statement"})
ELSE_CONTAINERS = frozenset({"else_clause", "else"})
CONTROL_KINDS = frozenset(
    {"for_statement", "for_in_statement", "while_statement", "do_statement"}
    | {"try_statement", "with_statement", "match_statement", "switch_statement"}
)
ANONYMOUS_FUNCTION_KINDS = frozenset({"lambda", "arrow_function", "function_expression"})
COMPREHENSION_KINDS = frozenset(
    {"list_comprehension", "set_comprehension", "dictionary_comprehension", "generator_expression"}
)
LEVEL_KINDS = IF_KINDS | CONTROL_KINDS | ANONYMOUS_FUNCTION_KINDS | COMPREHENSION_KINDS
NAMED_FUNCTION_KINDS = frozenset(
    {"function_definition", "function_declaration", "generator_function_declaration", "method_definition"}
)
FUNCTION_KINDS = NAMED_FUNCTION_KINDS | ANONYMOUS_FUNCTION_KINDS
NESTED_SCOPE_KINDS = FUNCTION_KINDS | {"class_definition"}
ASYNC_KINDS = frozenset({"function_definition", "for_statement", "with_statement"})
CALL_KINDS = frozenset({"call", "call_expression"})
COMMENT_KINDS = frozenset({"comment", "line_comment", "block_comment"})
DOCUMENTATION_PREFIXES = ("///", "//!", "/**", "/*!")
DOCSTRING_CONTAINERS = frozenset({"module", "block"})
DOCSTRING_LANGUAGES = frozenset({"python"})
NAME_BINDING_KINDS = frozenset(
    {"variable_declarator", "assignment", "assignment_expression", "pair", "public_field_definition"}
    | {"field_definition"}
)


@dataclass(frozen=True)
class FunctionSpan:
    name: str
    start_line: int
    end_line: int


@dataclass(frozen=True)
class CommentText:
    line: int
    text: str
    is_documentation: bool


def is_first_docstring(node: SyntaxNode) -> bool:
    if node.type == "string":
        return True
    first = node.named_child(0) if node.type == "expression_statement" and node.named_child_count == 1 else None
    return first is not None and first.type == "string"


def _index_nodes(root: SyntaxNode) -> dict[str, list[SyntaxNode]]:
    pending = [root]
    pop, append_p, extend_p = pending.pop, pending.append, pending.extend
    by_type: dict[str, list[SyntaxNode]] = defaultdict(list)
    by_id: dict[int, list[SyntaxNode]] = {}
    group_for = by_id.get
    while pending:
        node = pop()
        kind_id = node.kind_id
        if (group := group_for(kind_id)) is None:
            group = by_id[kind_id] = by_type[node.type]
        group.append(node)
        count = node.named_child_count
        if count == 1 and (child := node.named_child(0)) is not None:
            append_p(child)
        elif count > 1:
            children = node.named_children
            children.reverse()
            extend_p(children)
    return dict(by_type)


@dataclass(frozen=True)
class ParsedFile:
    path: str
    language: str
    text: str
    tree: SyntaxTree
    derived: dict[object, object] = field(default_factory=dict, init=False, repr=False, compare=False)

    @cached_property
    def root(self) -> Node:
        return self.tree.root_node

    @cached_property
    def is_ascii(self) -> bool:
        return self.text.isascii()

    @cached_property
    def lines(self) -> tuple[str, ...]:
        return tuple(self.text.splitlines())

    @cached_property
    def pure_path(self) -> PurePath:
        return PurePath(self.path)

    @cached_property
    def is_test(self) -> bool:
        return is_test_path(self.pure_path)

    def text_of(self, node: SyntaxNode | None) -> str | None:
        if node is None:
            return None
        if self.is_ascii:
            return self.text[node.start_byte : node.end_byte]
        raw = node.text
        return None if raw is None else raw.decode(errors="replace")

    @cached_property
    def nodes_by_type(self) -> dict[str, list[SyntaxNode]]:
        return _index_nodes(self.root)

    @cached_property
    def nodes(self) -> tuple[SyntaxNode, ...]:
        pending = [self.root]
        ordered: list[SyntaxNode] = []
        pop, append_p, extend_p = pending.pop, pending.append, pending.extend
        append_o = ordered.append
        while pending:
            node = pop()
            append_o(node)
            count = node.named_child_count
            if count == 1 and (child := node.named_child(0)) is not None:
                append_p(child)
            elif count > 1:
                children = node.named_children
                children.reverse()
                extend_p(children)
        return tuple(ordered)

    @cached_property
    def functions(self) -> list[FunctionSpan]:
        return [
            FunctionSpan(
                self.text_of(node.child_by_field_name("name"))
                or (None if node.parent is None else self.text_of(node.parent.child_by_field_name("name")))
                or "<anonymous>",
                node.start_point.row + 1,
                node.end_point.row + 1,
            )
            for node in self.nodes_of(*FUNCTION_KINDS)
        ]

    @cached_property
    def comments(self) -> list[CommentText]:
        items = [
            CommentText(
                node.start_point.row + 1,
                text := self.text_of(node) or "",
                is_documentation=text.lstrip().startswith(DOCUMENTATION_PREFIXES),
            )
            for kind in COMMENT_KINDS
            for node in self.nodes_by_type.get(kind, ())
        ]
        if self.language in DOCSTRING_LANGUAGES:
            containers = (node for kind in DOCSTRING_CONTAINERS for node in self.nodes_by_type.get(kind, ()))
            firsts = (node.named_child(0) for node in containers if node.named_child_count)
            items.extend(
                CommentText(node.start_point.row + 1, self.text_of(node) or "", is_documentation=True)
                for node in firsts
                if node is not None and is_first_docstring(node)
            )
        return sorted(items, key=lambda comment: comment.line) if len(items) > 1 else items

    def nodes_of(self, *kinds: str) -> list[SyntaxNode]:
        by_type = self.nodes_by_type
        if len(kinds) == 1:
            return by_type.get(kinds[0], [])
        groups = [found for kind in dict.fromkeys(kinds) if (found := by_type.get(kind)) is not None]
        if not groups:
            return []
        if len(groups) == 1:
            return groups[0]
        return sorted(chain.from_iterable(groups), key=lambda node: (node.start_byte, -node.end_byte))

    def shared[T](self, kind: type[T], compute: Callable[[ParsedFile], T]) -> T:
        found = self.derived.get(compute)
        if isinstance(found, kind):
            return found
        value = compute(self)
        self.derived[compute] = value
        return value
