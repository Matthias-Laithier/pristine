import ast
import os
import posixpath
import sys
from collections.abc import Iterator

from pristine.checks.composition.architecture.declared_deps.pyproject import (
    PyDeps,
    PyprojectCache,
    matches_declared,
    norm_pkg,
)
from pristine.files.classification import is_generated
from pristine.files.path_roles import PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material
from pristine.imports.repository import session as repository_session
from pristine.reports.findings import Finding, Severity

CHECK_ID = "DEP-15"
EXEMPT_DIRS = frozenset({"scripts", "migrations", "alembic", "docs", "examples", "benchmarks", "tools"})
EXEMPT_FILES = frozenset({PYTEST_CONFTEST, "tasks.py", "noxfile.py", "fabfile.py", "setup.py", "manage.py"})
STDLIB_NAMES = frozenset(sys.stdlib_module_names) | {"__future__", "typing_extensions"}
DEV_MSG = "production code imports dev dependency '{}'; move it to [project.dependencies] or remove it"
MISSING_MSG = "imports undeclared Python package '{}' not listed in pyproject.toml"


def _is_type_checking_if(node: ast.If) -> bool:
    test = node.test
    if isinstance(test, ast.Name):
        return test.id == "TYPE_CHECKING"
    return isinstance(test, ast.Attribute) and test.attr == "TYPE_CHECKING"


def _handler_catches_import_error(handler: ast.ExceptHandler) -> bool:
    if handler.type is None:
        return True
    names = handler.type.elts if isinstance(handler.type, ast.Tuple) else (handler.type,)
    return any(isinstance(n, ast.Name) and n.id in {"ImportError", "ModuleNotFoundError"} for n in names)


def _child_stmts(stmt: ast.stmt) -> list[ast.stmt]:
    kids = [c for a in ("body", "orelse", "finalbody") for c in (getattr(stmt, a, None) or ())]
    branches = getattr(stmt, "handlers", ()) or getattr(stmt, "cases", ())
    return [*kids, *(c for b in branches for c in b.body)]


def _import_roots(stmt: ast.Import) -> list[tuple[str, int]]:
    return [(alias.name.split(".", 1)[0], stmt.lineno) for alias in stmt.names]


def _is_skipped_branch(stmt: ast.stmt) -> bool:
    if isinstance(stmt, ast.If):
        return _is_type_checking_if(stmt)
    return isinstance(stmt, ast.Try) and any(_handler_catches_import_error(h) for h in stmt.handlers)


def _runtime_py_imports(tree: ast.Module) -> Iterator[tuple[str, int]]:
    pending: list[ast.stmt] = list(reversed(tree.body))
    while pending:
        stmt = pending.pop()
        if isinstance(stmt, ast.Import):
            yield from _import_roots(stmt)
        elif isinstance(stmt, ast.ImportFrom) and stmt.level == 0 and stmt.module is not None and stmt.module:
            yield stmt.module.split(".", 1)[0], stmt.lineno
        elif not _is_skipped_branch(stmt) and not isinstance(stmt, ast.ImportFrom):
            pending.extend(reversed(_child_stmts(stmt)))


def _is_exempt_dir(directory: str) -> bool:
    return any(p.lower() in EXEMPT_DIRS or holds_test_material(p) for p in directory.split("/") if p)


def _eligible_py_paths(paths: list[str]) -> Iterator[tuple[str, str]]:
    for path in sorted(set(paths)):
        if not path.endswith(".py"):
            continue
        directory, _, name = path.rpartition("/")
        if name not in EXEMPT_FILES and TEST_FILE_NAME.fullmatch(name) is None and not _is_exempt_dir(directory):
            yield path, directory


def _file_findings(path: str, tree: ast.Module, deps: PyDeps, extra_local: frozenset[str]) -> Iterator[Finding]:
    runtime, dev, local = deps
    all_local = local | extra_local
    seen: set[str] = set()
    for raw_mod, line in _runtime_py_imports(tree):
        if raw_mod in STDLIB_NAMES or raw_mod in seen:
            continue
        seen.add(raw_mod)
        norm = norm_pkg(raw_mod)
        if norm in all_local or matches_declared(norm, runtime):
            continue
        if matches_declared(norm, dev):
            yield Finding(path, line, CHECK_ID, Severity.ERROR, DEV_MSG.format(raw_mod))
        elif runtime:
            yield Finding(path, line, CHECK_ID, Severity.WARNING, MISSING_MSG.format(raw_mod))


def check_python_declared_deps(paths: list[str]) -> list[Finding]:
    findings, cache, cwd = list[Finding](), PyprojectCache(), os.getcwd()
    for path, rel_dir in _eligible_py_paths(paths):
        abs_dir = posixpath.join(cwd, rel_dir)
        deps = cache.find(abs_dir)
        if deps is None:
            continue
        source = repository_session.session_read_source(path)
        if source is None or is_generated(source.text):
            continue
        tree = repository_session.parsed_ast(path, source.text)
        if tree is not None:
            findings.extend(_file_findings(path, tree, deps, cache.nearby_locals(abs_dir)))
    return findings
