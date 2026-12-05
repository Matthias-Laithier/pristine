import os
from functools import lru_cache
from pathlib import PurePosixPath

from pristine.checks.core.readability.function_clones.bodies import MINIMUM_STATEMENTS, FunctionBody
from pristine.checks.core.readability.function_clones.python_clones import clone_groups
from pristine.checks.core.readability.function_clones.scripts import SCRIPT_SUFFIXES, ScriptBody, script_groups
from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import PYTEST_CONFTEST, TEST_FILE_NAME, VENDORED_DIRECTORIES, holds_test_material
from pristine.imports.repository import with_repository_files
from pristine.reports.findings import Finding, Severity

CHECK_ID = "STR-10"
PYTHON_SUFFIX = ".py"
COMPARED_SUFFIXES = frozenset({PYTHON_SUFFIX, *SCRIPT_SUFFIXES})
EXEMPT_FOLDER_NAMES = frozenset({"alembic", "template", "templates"})
EXTRACTION_ADVICE = "extract the shared behavior into one function or method that every caller uses"


@lru_cache(maxsize=8192)
def is_test_directory(directory: str) -> bool:
    return any(holds_test_material(part) for part in directory.split("/"))


def is_test_name(name: str) -> bool:
    return name == PYTEST_CONFTEST or TEST_FILE_NAME.fullmatch(name) is not None


def source_path(path: str) -> str:
    if "//" in path or "/./" in path or path.startswith("./") or path.endswith(("/", "/.")):
        return str(PurePosixPath(path))
    return path or "."


@lru_cache(maxsize=8192)
def _compares_directory(directory: str) -> bool:
    parts = directory.split("/")
    return (
        VENDORED_DIRECTORIES.isdisjoint(parts)
        and not is_test_directory(directory)
        and not any(
            (low := name.lower()) in EXEMPT_FOLDER_NAMES or "migration" in low or low.endswith("generated")
            for name in parts
        )
    )


def _compared_suffix(path: str) -> str:
    folder, _, name = path.rpartition("/")
    suffix = os.path.splitext(name)[1]
    if suffix in COMPARED_SUFFIXES and not is_test_name(name) and _compares_directory(folder):
        return suffix
    return ""


def clone_finding(group: list[FunctionBody] | list[ScriptBody], checked: set[str]) -> Finding | None:
    reported = next((body for body in group if body.path in checked), None)
    if reported is None:
        return None
    others = ", ".join(f"{body.name} at {body.path}:{body.line}" for body in group if body is not reported)
    message = f"function {reported.name} has the same body as {others}; {EXTRACTION_ADVICE}"
    return Finding(reported.path, reported.line, CHECK_ID, Severity.WARNING, message)


def check_function_clones(paths: list[str]) -> list[Finding]:
    checked = set(paths)
    suffixes = {_compared_suffix(path) for path in paths}
    if not suffixes.intersection(COMPARED_SUFFIXES):
        return []
    python, scripts = [], []
    checked_scripts = not SCRIPT_SUFFIXES.isdisjoint(suffixes)
    for path in with_repository_files(paths):
        suffix = _compared_suffix(path)
        if suffix == PYTHON_SUFFIX and PYTHON_SUFFIX in suffixes:
            python.append(path)
        elif checked_scripts and suffix in SCRIPT_SUFFIXES:
            scripts.append(path)
    groups, failures = script_groups(scripts)
    python_groups = clone_groups(python)
    findings = (clone_finding(group, checked) for group in [*python_groups, *groups])
    return [finding for finding in findings if finding is not None] + failures


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Identical Function Bodies",
    summary=(
        f"Python functions and methods whose bodies of at least {MINIMUM_STATEMENTS} statements are identical "
        "after parsing, identifiers included, across the repository. Test, generated, vendored, migration, and "
        "template files, overloads, abstract methods, and protocol stubs are exempt. Each group is reported once, "
        "on its first checked member. JS/TS functions, methods, and block-bodied arrows use exact syntax trees, "
        "including identifiers and literal spelling, with comments and optional semicolons ignored, at the same threshold."
    ),
    run=check_function_clones,
)
