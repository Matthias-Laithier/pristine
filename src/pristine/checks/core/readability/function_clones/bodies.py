import ast
import hashlib
import re
from collections import Counter
from collections.abc import Iterator
from dataclasses import dataclass

from pristine.imports.repository import parsed_ast
from pristine.syntax.nodes import FUNCTION_KINDS, ParsedFile, SyntaxNode
from pristine.syntax.parsing import function_name, line_of
from pristine.syntax.python_scopes import own_nodes

MINIMUM_STATEMENTS = 6
MINIMUM_CODE_LINES = 3
EXEMPT_DECORATORS = frozenset({"overload", "abstractmethod"})
BLOCK_FIELDS = ("body", "orelse", "finalbody", "handlers", "cases")
PARAMETERS = r"\((?:[^()]++|\((?:[^()]++|\([^()]*+\))*+\))*+\)"
DEFINITION = re.compile(
    r"^(?P<indent>[ \t]*)(?:async[ \t]+)?def[ \t]+\w+[ \t]*(?:\[[^\]\n]*\])?[ \t]*" + PARAMETERS + r"[^:]*:[^\n]*\n"
    r"(?P<body>(?:(?P=indent)[ \t]++[^\n]*+\n|[ \t]*+\n)*+)",
    re.MULTILINE,
)
DOCSTRING = re.compile(r"\s*[rRuU]?(?:\"\"\"[\s\S]*?\"\"\"|'''[\s\S]*?'''|\"[^\"\n]*\"|'[^'\n]*')")
COMMENT_OR_STRING_PREFIX = re.compile(r"#[^\n]*|\b[rRbBuUfF]{1,2}(?=['\"])")
LAYOUT_CHARACTERS = str.maketrans("", "", " \t\n\r\f\v(),'\"\\")
CODE_LINE = re.compile(r"^[ \t]*+[^\s#]", re.MULTILINE)
SCRIPT_FUNCTIONS = FUNCTION_KINDS | {"generator_function"}
OWN_BOUNDARIES = FUNCTION_KINDS | {"class_declaration", "class"}
STATEMENTS = frozenset({"lexical_declaration", "variable_declaration"})
IGNORED = frozenset({"comment", ";"})

type FunctionNode = ast.FunctionDef | ast.AsyncFunctionDef


@dataclass(frozen=True)
class TextBlock:
    path: str
    line: int
    key: str


@dataclass(frozen=True)
class FunctionBody:
    path: str
    line: int
    name: str
    shape: str


def text_blocks(path: str, text: str) -> Iterator[TextBlock]:
    line, position = 1, 0
    for definition in DEFINITION.finditer(text):
        line += text.count("\n", position, definition.start())
        position = definition.start()
        raw = definition.group("body")
        doc = DOCSTRING.match(raw)
        body = raw if doc is None else raw[doc.end() :]
        if _has_code_lines(body):
            yield TextBlock(path, line, COMMENT_OR_STRING_PREFIX.sub("", body).translate(LAYOUT_CHARACTERS))


def _has_code_lines(body: str) -> bool:
    matches = CODE_LINE.finditer(body)
    return all(next(matches, None) is not None for _ in range(MINIMUM_CODE_LINES))


def repeated_blocks(blocks: list[TextBlock]) -> list[TextBlock]:
    counts = Counter(block.key for block in blocks)
    return [block for block in blocks if counts[block.key] > 1]


def expression_name(expression: ast.expr) -> str | None:
    if isinstance(expression, ast.Call | ast.Subscript):
        return expression_name(expression.func if isinstance(expression, ast.Call) else expression.value)
    if isinstance(expression, ast.Attribute):
        return expression.attr
    return expression.id if isinstance(expression, ast.Name) else None


def _is_protocol(node: ast.AST) -> bool:
    return isinstance(node, ast.ClassDef) and any(expression_name(base) == "Protocol" for base in node.bases)


def defined_functions(node: ast.AST) -> Iterator[FunctionNode]:
    for child in ast.iter_child_nodes(node):
        if isinstance(child, ast.FunctionDef | ast.AsyncFunctionDef):
            yield child
        elif not isinstance(child, ast.expr) and not _is_protocol(child):
            yield from defined_functions(child)


def statement_count(nodes: list[ast.AST]) -> int:
    return sum(
        isinstance(node, ast.stmt) + statement_count([c for field in BLOCK_FIELDS for c in getattr(node, field, ())])
        for node in nodes
    )


def clone_candidate(path: str, function: FunctionNode) -> FunctionBody | None:
    if any(expression_name(decorator) in EXEMPT_DECORATORS for decorator in function.decorator_list):
        return None
    statements = function.body[1:] if ast.get_docstring(function, clean=False) is not None else function.body
    if statement_count(list[ast.AST](statements)) < MINIMUM_STATEMENTS:
        return None
    return FunctionBody(path, function.lineno, function.name, "\n".join(map(ast.dump, statements)))


def function_bodies(path: str, text: str, lines: set[int]) -> list[FunctionBody]:
    module = parsed_ast(path, text)
    if module is None:
        return []
    return [
        candidate
        for fn in defined_functions(module)
        if fn.lineno in lines and (candidate := clone_candidate(path, fn)) is not None
    ]


def _hash_shape(root: SyntaxNode, content: bytes) -> str:
    digest = hashlib.sha256()
    update = digest.update
    stack: list[SyntaxNode | None] = [root]
    pop, append, extend = stack.pop, stack.append, stack.extend
    while stack:
        node = pop()
        if node is None:
            update(b")")
            continue
        update(b"(" + node.type.encode() + b"\x00")
        kept = [child for child in node.children if child.type not in IGNORED] if node.child_count else []
        if kept:
            append(None)
            kept.reverse()
            extend(kept)
        else:
            raw = content[node.start_byte : node.end_byte]
            update(b":" + len(raw).to_bytes(4, "big") + raw + b")")
    return digest.hexdigest()


def _long_script_body(body: SyntaxNode) -> bool:
    count = 0
    for node in own_nodes(body, OWN_BOUNDARIES):
        kind = node.type
        if not kind.endswith("_statement") and kind not in STATEMENTS:
            continue
        count += 1
        if count == MINIMUM_STATEMENTS:
            return True
    return False


def script_block(function: SyntaxNode, content: bytes) -> tuple[int, str] | None:
    body = function.child_by_field_name("body")
    if body is None or body.type != "statement_block" or not _long_script_body(body):
        return None
    return line_of(function), f"{_hash_shape(body, content)}:{function_name(function)}"


def script_blocks_from_parsed(parsed: ParsedFile, source_bytes: bytes | None = None) -> tuple[tuple[int, str], ...]:
    content = parsed.text.encode() if source_bytes is None else source_bytes
    return tuple(
        block for node in parsed.nodes_of(*SCRIPT_FUNCTIONS) if (block := script_block(node, content)) is not None
    )
