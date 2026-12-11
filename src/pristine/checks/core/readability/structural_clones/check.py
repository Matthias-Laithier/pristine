import ast
from pathlib import Path, PurePosixPath

from pristine.checks.core.readability.function_clones.check import (
    COMPARED_SUFFIXES,
    PYTHON_SUFFIX,
    is_compared_python,
    is_compared_script,
)
from pristine.checks.core.readability.structural_clones.collection import (
    python_structural_groups,
    script_structural_groups,
)
from pristine.checks.core.readability.structural_clones.python_shapes import python_structural_records
from pristine.checks.core.readability.structural_clones.records import (
    MINIMUM_FLAT_STATEMENTS,
    MINIMUM_STATEMENTS,
    StructuralBody,
    distinct_counterparts,
    format_witness,
)
from pristine.checks.core.readability.structural_clones.script_shapes import script_structural_records
from pristine.checks.definitions import PathCheck
from pristine.contract.loading import contract_relative, load_contract
from pristine.contract.schema import ContractError, RepoContract
from pristine.imports.repository.files import expand_repository_files
from pristine.reports.findings import Finding, Severity
from pristine.syntax.nodes import ParsedFile

CHECK_ID = "STR-22"
DEFAULT_ADVICE = "parameterize and extract the shared logic into one function or method that every caller uses"
ISOLATED_ADVICE = "extract the shared logic into a lower shared module if these isolated features share the same domain"


def python_worker_records(path: str, tree: ast.Module | None) -> tuple[tuple[int, str], ...]:
    if tree is None or not is_compared_python(path):
        return ()
    return python_structural_records(tree)


def script_worker_records(
    path: str, parsed: ParsedFile, source_bytes: bytes | None = None
) -> tuple[tuple[int, str], ...]:
    if not is_compared_script(path):
        return ()
    return script_structural_records(parsed, source_bytes)


def _contract_for(paths: list[str]) -> RepoContract | None:
    anchor = next((Path(path) for path in paths if Path(path).exists()), Path("."))
    try:
        return load_contract(anchor)
    except ContractError:
        return None


def _isolated_feature(path: str, contract: RepoContract | None) -> str | None:
    if contract is None or not contract.isolated:
        return None
    rel = contract_relative(path, contract.root_dir)
    parts = PurePosixPath(rel).parts
    for pattern in contract.isolated:
        pattern_parts = PurePosixPath(pattern.rstrip("/")).parts
        if len(parts) <= len(pattern_parts):
            continue
        prefix = PurePosixPath(*parts[: len(pattern_parts)])
        if prefix.full_match(pattern.rstrip("/")):
            return str(prefix)
    return None


def _spans_isolated_features(
    reported: StructuralBody, counterparts: list[StructuralBody], contract: RepoContract | None
) -> bool:
    if (origin := _isolated_feature(reported.path, contract)) is None:
        return False
    return all(
        (other_feature := _isolated_feature(other.path, contract)) is not None and other_feature != origin
        for other in counterparts
    )


def _structural_finding(
    group: list[StructuralBody], checked: set[str], contract: RepoContract | None
) -> Finding | None:
    reported = next((body for body in group if body.path in checked), None)
    if reported is None:
        return None
    counterparts = distinct_counterparts(reported, group)
    if not counterparts:
        return None
    others = ", ".join(
        f"{other.name} at {other.path}:{other.line}{format_witness(reported.bindings, other.bindings)}"
        for other in counterparts
    )
    advice = ISOLATED_ADVICE if _spans_isolated_features(reported, counterparts, contract) else DEFAULT_ADVICE
    message = f"function {reported.name} duplicates the logic of {others}; {advice}"
    return Finding(reported.path, reported.line, CHECK_ID, Severity.WARNING, message)


def check_structural_clones(paths: list[str]) -> list[Finding]:
    has_python = any(map(is_compared_python, paths))
    has_scripts = any(map(is_compared_script, paths))
    if not (has_python or has_scripts):
        return []
    checked = set(paths)
    expanded, stats = expand_repository_files(paths, capture_stats=True, suffixes=COMPARED_SUFFIXES)
    python = [path for path in expanded if is_compared_python(path)]
    scripts = [path for path in expanded if not path.endswith(PYTHON_SUFFIX) and is_compared_script(path)]
    python_groups = python_structural_groups(python if has_python else [], stats)
    script_groups_found, failures = script_structural_groups(scripts if has_scripts else [], stats)
    all_groups = [*python_groups, *script_groups_found]
    contract = _contract_for(paths) if all_groups else None
    findings = (_structural_finding(group, checked, contract) for group in all_groups)
    return [finding for finding in findings if finding is not None] + failures


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Structural Function Clones",
    summary=(
        f"Python and JS/TS/JSX/TSX functions, methods, and block-bodied arrows of at least {MINIMUM_STATEMENTS} "
        f"statements with control flow (or {MINIMUM_FLAT_STATEMENTS}+ flat statements) whose logic is identical "
        "after alpha-normalizing local variable and parameter names while keeping free names, callees, attributes, "
        "object/destructuring keys, operators, literals, and explicit types intact. Exact clones already covered by "
        "STR-10 are not double-reported; test, generated, vendored, migration, and template files, overloads, "
        "abstract methods, and protocol stubs are exempt."
    ),
    run=check_structural_clones,
)
