import os
from collections import defaultdict
from pathlib import PurePath

from pristine.checks.core.readability.function_clones.bodies import (
    MINIMUM_STATEMENTS,
    FunctionBody,
    function_bodies,
    repeated_blocks,
    text_blocks,
)
from pristine.checks.core.readability.function_clones.scripts import SCRIPT_SUFFIXES, ScriptBody, script_groups
from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import is_test_path, is_vendored
from pristine.imports.repository import session_read_source, with_repository_files
from pristine.reports.findings import Finding, Severity

CHECK_ID = "STR-10"
PYTHON_SUFFIX = ".py"
COMPARED_SUFFIXES = frozenset({PYTHON_SUFFIX, *SCRIPT_SUFFIXES})
EXEMPT_FOLDER_NAMES = frozenset({"alembic", "template", "templates"})
EXTRACTION_ADVICE = "extract the shared behavior into one function or method that every caller uses"


def is_compared(path: str) -> bool:
    if os.path.splitext(path)[1] not in COMPARED_SUFFIXES:
        return False
    pure = PurePath(path)
    exempt = any(
        (low := name.lower()) in EXEMPT_FOLDER_NAMES or "migration" in low or low.endswith("generated")
        for name in pure.parts[:-1]
    )
    return not (is_test_path(pure) or is_vendored(pure) or exempt)


def clone_groups(paths: list[str]) -> list[list[FunctionBody]]:
    sources: dict[str, str] = {}
    blocks = []
    for path in paths:
        if (
            path.endswith(PYTHON_SUFFIX)
            and (source := session_read_source(path)) is not None
            and (found := list(text_blocks(path, source.text)))
        ):
            sources[path] = source.text
            blocks.extend(found)
    keys = {(block.path, block.line): block.key for block in repeated_blocks(blocks)}
    if not keys:
        return []
    lines: dict[str, set[int]] = defaultdict(set)
    for path, line in keys:
        lines[path].add(line)
    groups: dict[tuple[str, str], list[FunctionBody]] = defaultdict(list)
    for path in sorted(lines):
        for body in function_bodies(path, sources[path], lines[path]):
            groups[keys[body.path, body.line], body.shape].append(body)
    return [sorted(group, key=lambda body: (body.path, body.line)) for group in groups.values() if len(group) > 1]


def clone_finding(group: list[FunctionBody] | list[ScriptBody], checked: set[str]) -> Finding | None:
    reported = next((body for body in group if body.path in checked), None)
    if reported is None:
        return None
    others = ", ".join(f"{body.name} at {body.path}:{body.line}" for body in group if body is not reported)
    message = f"function {reported.name} has the same body as {others}; {EXTRACTION_ADVICE}"
    return Finding(reported.path, reported.line, CHECK_ID, Severity.WARNING, message)


def check_function_clones(paths: list[str]) -> list[Finding]:
    checked = set(paths)
    checked_python = any(path.endswith(PYTHON_SUFFIX) and is_compared(path) for path in paths)
    checked_scripts = any(os.path.splitext(path)[1] in SCRIPT_SUFFIXES and is_compared(path) for path in paths)
    if not checked_python and not checked_scripts:
        return []
    compared = [path for path in with_repository_files(paths) if is_compared(path)]
    scripts = [path for path in compared if os.path.splitext(path)[1] in SCRIPT_SUFFIXES] if checked_scripts else []
    groups, failures = script_groups(scripts)
    python_groups = clone_groups(compared) if checked_python else []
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
