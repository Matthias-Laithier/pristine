import ast
import hashlib
import re
from collections import Counter
from collections.abc import Iterator
from dataclasses import dataclass

from pristine.checks.core.readability.function_clones.script_shapes import (
    MINIMUM_STATEMENTS,
    SCRIPT_FUNCTIONS,
    ShapeTable,
    long_script_body_full,
    long_with_table,
    serialize_body,
    serialize_iterative,
    table_for,
)
from pristine.syntax.nodes import ParsedFile, SyntaxNode
from pristine.syntax.parsing import function_name, line_of
lazy from pristine.imports.repository import parsed_ast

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


def script_block(function: SyntaxNode, content: bytes, language: str | None = None) -> tuple[int, str] | None:
    body = function.child_by_field_name("body")
    if body is None or body.type != "statement_block" or not body.named_child_count:
        return None
    if not (long_script_body_full(body) if language is None else long_with_table(body, table_for(language))):
        return None
    raw = (
        serialize_iterative(body, content)
        if language is None
        else serialize_body(body, content, table_for(language), {})
    )
    return line_of(function), f"{hashlib.sha256(raw).hexdigest()}:{function_name(function)}"


def _long_bodies(parsed: ParsedFile, table: ShapeTable) -> list[tuple[SyntaxNode, SyntaxNode]]:
    by_type = parsed.nodes_by_type
    groups = [found for kind in SCRIPT_FUNCTIONS if (found := by_type.get(kind)) is not None]
    if not groups:
        return []
    has_gen, stmt_block_id = "generator_function" in by_type, table.stmt_block_id
    longs = [
        (fn, body)
        for group in groups
        for fn in group
        if (body := fn.child_by_field_name("body")) is not None
        and body.kind_id == stmt_block_id
        and (long_script_body_full(body) if has_gen else bool(body.named_child_count) and long_with_table(body, table))
    ]
    if len(groups) > 1 and len(longs) > 1:
        longs.sort(key=lambda pair: (pair[0].start_byte, -pair[0].end_byte))
    return longs


def script_blocks_from_parsed(parsed: ParsedFile, source_bytes: bytes | None = None) -> tuple[tuple[int, str], ...]:
    table = table_for(parsed.language)
    if not (longs := _long_bodies(parsed, table)):
        return ()
    content = parsed.text.encode() if source_bytes is None else source_bytes
    use_memo = len(longs) > 1
    ordered = sorted(longs, key=lambda pair: pair[1].end_byte - pair[1].start_byte) if use_memo else longs
    memo, hashes = dict[int, bytes](), dict[int, str]()
    for _, body in ordered:
        serialized = serialize_body(body, content, table, memo)
        if use_memo:
            memo[body.id] = serialized
        hashes[body.id] = hashlib.sha256(serialized).hexdigest()
    return tuple((line_of(fn), f"{hashes[body.id]}:{function_name(fn)}") for fn, body in longs)
