import ast
import posixpath

from pristine.imports.edges import SourceFile
from pristine.imports.repository.session import parsed_ast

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


def _is_python_barrel(path: str, text: str) -> bool:
    if not text.strip():
        return True
    module = parsed_ast(path, text)
    if module is None:
        return False
    return all(
        isinstance(statement, (ast.Import, ast.ImportFrom)) or _is_all_assignment(statement) or _is_docstring(statement)
        for statement in module.body
    )


def _basename(path: str) -> str:
    if path.endswith("/"):
        return posixpath.basename(path)
    slash = path.rfind("/")
    return path[slash + 1 :] if slash >= 0 else path


def is_pure_barrel(path: str, text: str) -> bool:
    name = _basename(path)
    if name in SCRIPT_INDEX_NAMES:
        return True
    return name == "__init__.py" and _is_python_barrel(path, text)


def is_pure_barrel_source(source: SourceFile) -> bool:
    name = _basename(source.path)
    if name in SCRIPT_INDEX_NAMES:
        return True
    return name == "__init__.py" and _is_python_barrel(source.path, source.text)


def pure_barrels(sources: dict[str, SourceFile]) -> set[str]:
    return {path for path, source in sources.items() if is_pure_barrel_source(source)}
