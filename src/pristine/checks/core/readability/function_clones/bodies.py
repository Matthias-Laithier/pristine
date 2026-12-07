import ast
import hashlib
import re
from collections import Counter
from collections.abc import Iterable, Iterator
from dataclasses import dataclass

from pristine.checks.core.readability.function_clones.script_shapes import (
    MINIMUM_STATEMENTS,
    SCRIPT_FUNCTIONS,
    ShapeTable,
    long_script_body_full,
    long_with_table,
    serialize_body,
    table_for,
)
from pristine.syntax.nodes import ParsedFile, SyntaxNode
from pristine.syntax.parsing import function_name, line_of
lazy from pristine.imports.python_statements import parse_python_ast

MINIMUM_CODE_LINES = 3
EXEMPT_DECORATORS = frozenset({"overload", "abstractmethod"})
BLOCK_FIELDS = ("body", "handlers", "orelse", "finalbody", "cases")
FUNCTION_NODES = (ast.FunctionDef, ast.AsyncFunctionDef)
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


def defined_functions(nodes: Iterable[ast.AST], lines: set[int]) -> Iterator[FunctionNode]:
    for node in nodes:
        if _is_protocol(node):
            continue
        if not isinstance(node, FUNCTION_NODES):
            yield from defined_functions(_nested_statements(node), lines)
        elif node.lineno in lines:
            yield node


def _nested_statements(node: ast.AST) -> Iterator[ast.AST]:
    for field in BLOCK_FIELDS:
        yield from (child for child in getattr(node, field, ()) if isinstance(child, ast.AST))


def _long_python_body(nodes: list[ast.stmt]) -> bool:
    if len(nodes) >= MINIMUM_STATEMENTS:
        return True
    remaining, pending = MINIMUM_STATEMENTS, list[ast.AST](nodes)
    while pending:
        node = pending.pop()
        remaining -= isinstance(node, ast.stmt)
        if not remaining:
            return True
        pending.extend(_nested_statements(node))
    return False


def clone_candidate(path: str, function: FunctionNode) -> FunctionBody | None:
    if any(expression_name(decorator) in EXEMPT_DECORATORS for decorator in function.decorator_list):
        return None
    statements = function.body[1:] if ast.get_docstring(function, clean=False) is not None else function.body
    if not _long_python_body(statements):
        return None
    return FunctionBody(path, function.lineno, function.name, "\n".join(map(ast.dump, statements)))


def function_bodies(path: str, text: str, lines: set[int]) -> list[FunctionBody]:
    module = parse_python_ast(text)
    if module is None:
        return []
    return [candidate for fn in defined_functions(module.body, lines) if (candidate := clone_candidate(path, fn))]


def long_script_bodies(
    functions: list[SyntaxNode], table: ShapeTable, *, full_count: bool
) -> list[tuple[SyntaxNode, SyntaxNode]]:
    return [
        (fn, body)
        for fn in functions
        if (body := fn.child_by_field_name("body")) is not None
        and body.kind_id == table.stmt_block_id
        and body.named_child_count
        and (long_script_body_full(body) if full_count else long_with_table(body, table))
    ]


def script_body_records(
    longs: list[tuple[SyntaxNode, SyntaxNode]], content: bytes, table: ShapeTable
) -> tuple[tuple[int, str], ...]:
    if not longs:
        return ()
    use_memo = len(longs) > 1
    ordered = sorted(longs, key=lambda pair: pair[1].end_byte - pair[1].start_byte) if use_memo else longs
    memo, hashes = dict[int, bytes](), dict[int, str]()
    for _, body in ordered:
        serialized = serialize_body(body, content, table, memo)
        if use_memo:
            memo[body.id] = serialized
        hashes[body.id] = hashlib.sha256(serialized).hexdigest()
    return tuple((line_of(fn), f"{hashes[body.id]}:{function_name(fn)}") for fn, body in longs)


def script_blocks_from_parsed(parsed: ParsedFile, source_bytes: bytes | None = None) -> tuple[tuple[int, str], ...]:
    table, by_type = table_for(parsed.language), parsed.nodes_by_type
    groups = [found for kind in SCRIPT_FUNCTIONS if (found := by_type.get(kind)) is not None]
    if not groups:
        return ()
    functions = groups[0] if len(groups) == 1 else [fn for group in groups for fn in group]
    longs = long_script_bodies(functions, table, full_count="generator_function" in by_type)
    if len(groups) > 1 and len(longs) > 1:
        longs.sort(key=lambda pair: (pair[0].start_byte, -pair[0].end_byte))
    return script_body_records(longs, parsed.text.encode() if source_bytes is None else source_bytes, table)
