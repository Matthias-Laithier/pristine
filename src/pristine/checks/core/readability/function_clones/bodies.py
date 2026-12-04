import ast
import re
from collections import Counter
from collections.abc import Iterator
from dataclasses import dataclass

from pristine.imports.repository import parsed_ast

MINIMUM_STATEMENTS = 6
MINIMUM_CODE_LINES = 3
EXEMPT_DECORATORS = frozenset({"overload", "abstractmethod"})
BLOCK_FIELDS = ("body", "orelse", "finalbody", "handlers", "cases")
PARAMETERS = r"\((?:[^()]|\((?:[^()]|\([^()]*\))*\))*\)"
DEFINITION = re.compile(
    r"^(?P<indent>[ \t]*)(?:async[ \t]+)?def[ \t]+\w+[ \t]*(?:\[[^\]\n]*\])?[ \t]*" + PARAMETERS + r"[^:]*:[^\n]*\n"
    r"(?P<body>(?:(?P=indent)[ \t]+[^\n]*\n|[ \t]*\n)*)",
    re.MULTILINE,
)
DOCSTRING = re.compile(r"\s*[rRuU]?(?:\"\"\"[\s\S]*?\"\"\"|'''[\s\S]*?'''|\"[^\"\n]*\"|'[^'\n]*')")
COMMENT_OR_STRING_PREFIX = re.compile(r"#[^\n]*|\b[rRbBuUfF]{1,2}(?=['\"])")
LAYOUT_CHARACTERS = str.maketrans("", "", " \t\n\r\f\v(),'\"\\")
CODE_LINE = re.compile(r"^[ \t]*[^\s#]", re.MULTILINE)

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
    statements: list[ast.stmt]

    @property
    def shape(self) -> str:
        return "\n".join(ast.dump(statement) for statement in self.statements)


def text_blocks(path: str, text: str) -> Iterator[TextBlock]:
    line, position = 1, 0
    for definition in DEFINITION.finditer(text):
        line += text.count("\n", position, definition.start())
        position = definition.start()
        raw = definition.group("body")
        doc = DOCSTRING.match(raw)
        body = raw if doc is None else raw[doc.end() :]
        if len(CODE_LINE.findall(body)) >= MINIMUM_CODE_LINES:
            yield TextBlock(path, line, COMMENT_OR_STRING_PREFIX.sub("", body).translate(LAYOUT_CHARACTERS))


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
    return FunctionBody(path, function.lineno, function.name, statements)


def function_bodies(path: str, text: str, lines: set[int]) -> list[FunctionBody]:
    module = parsed_ast(path, text)
    if module is None:
        return []
    return [
        candidate
        for fn in defined_functions(module)
        if fn.lineno in lines and (candidate := clone_candidate(path, fn)) is not None
    ]
