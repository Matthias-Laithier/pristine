import ast
from pathlib import PurePosixPath

SCRIPT_INDEX_NAMES = frozenset(
    {"index.ts", "index.tsx", "index.js", "index.jsx", "index.mts", "index.cts", "index.mjs", "index.cjs"}
)


def _is_all_assignment(statement: ast.stmt) -> bool:
    if not isinstance(statement, ast.Assign) or len(statement.targets) != 1:
        return False
    target = statement.targets[0]
    return isinstance(target, ast.Name) and target.id == "__all__"


def _is_docstring(statement: ast.stmt) -> bool:
    return (
        isinstance(statement, ast.Expr)
        and isinstance(statement.value, ast.Constant)
        and isinstance(statement.value.value, str)
    )


def _is_python_barrel(text: str) -> bool:
    if not text.strip():
        return True
    try:
        module = ast.parse(text)
    except SyntaxError, ValueError, RecursionError, MemoryError:
        return False
    return all(
        isinstance(statement, (ast.Import, ast.ImportFrom)) or _is_all_assignment(statement) or _is_docstring(statement)
        for statement in module.body
    )


def is_pure_barrel(path: str, text: str) -> bool:
    name = PurePosixPath(path).name
    if name in SCRIPT_INDEX_NAMES:
        return True
    return name == "__init__.py" and _is_python_barrel(text)
