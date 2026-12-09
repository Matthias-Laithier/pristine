import ast
import re
import tomllib
from pathlib import Path

lazy from tree_sitter import Node

from pristine.syntax.parsing import ParsedFile, node_text
from pristine.syntax.python_calls import qualified_callee

PACKAGE_MAIN = "__main__.py"
TASK_DECORATORS = ("invoke.task", "invoke.tasks.task", "nox.session")
MAIN_GUARD = re.compile(r"^if __name__ == ['\"]__main__['\"]:", re.MULTILINE)


def is_within(qualified: str | None, modules: tuple[str, ...]) -> bool:
    return qualified is not None and any(qualified == m or qualified.startswith(f"{m}.") for m in modules)


def table(value: object, key: str) -> dict[object, object]:
    entry = value.get(key) if isinstance(value, dict) else None
    return dict[object, object](entry) if isinstance(entry, dict) else {}


def manifest_entry_modules(directory: Path) -> frozenset[str]:
    try:
        manifest = tomllib.loads((directory / "pyproject.toml").read_text())
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError):  # fmt: skip
        return frozenset[str]()
    project, poetry = table(manifest, "project"), table(table(manifest, "tool"), "poetry")
    scripts = (table(project, "scripts"), table(project, "gui-scripts"), table(poetry, "scripts"))
    return frozenset[str](
        target.partition(":")[0].strip()
        for entries in scripts
        for target in entries.values()
        if isinstance(target, str)
    )


def import_sources(node: ast.ImportFrom, package: str) -> list[str]:
    if node.level == 0:
        return [] if node.module is None else [node.module]
    if node.level > 1:
        return []
    return [f"{package}.{node.module}"] if node.module is not None else [f"{package}.{a.name}" for a in node.names]


def package_main_imports(directory: Path) -> frozenset[str]:
    try:
        tree = ast.parse((directory / PACKAGE_MAIN).read_text())
    except (OSError, UnicodeDecodeError, SyntaxError, ValueError):  # fmt: skip
        return frozenset[str]()
    return frozenset[str](
        source
        for node in ast.walk(tree)
        if isinstance(node, ast.ImportFrom)
        for source in import_sources(node, directory.name)
    )


def ends_with(parts: tuple[str, ...], dotted: str) -> bool:
    suffix = tuple(dotted.split("."))
    return parts[-len(suffix) :] == suffix


def is_named_entry(path: str) -> bool:
    location = Path(path).resolve()
    parts = location.with_suffix("").parts
    parts = parts[:-1] if parts[-1] == "__init__" else parts
    manifest_modules = (module for directory in location.parents for module in manifest_entry_modules(directory))
    if any(ends_with(parts, module) for module in manifest_modules):
        return True
    return any(ends_with(parts, source) and "." in source for source in package_main_imports(location.parent))


def is_task(decorator: Node, bindings: dict[str, str]) -> bool:
    name = (node_text(next(iter(decorator.named_children), None)) or "").partition("(")[0]
    return is_within(qualified_callee(name, bindings), TASK_DECORATORS)


def is_composition_root(parsed: ParsedFile, bindings: dict[str, str]) -> bool:
    if (
        parsed.text.startswith("#!")
        or MAIN_GUARD.search(parsed.text) is not None
        or parsed.pure_path.name == PACKAGE_MAIN
    ):
        return True
    return any(is_task(decorator, bindings) for decorator in parsed.nodes_of("decorator")) or is_named_entry(
        parsed.path
    )
