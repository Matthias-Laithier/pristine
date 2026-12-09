from pathlib import Path, PurePosixPath

from pristine.checks.composition.contract_boundaries.layers import layer_findings, layer_index
from pristine.checks.composition.contract_boundaries.ownership import (
    external_imports,
    module_matches,
    ownership_findings,
)
from pristine.checks.definitions import PathCheck
from pristine.contract.loading import contract_relative, load_contract, matches_glob
from pristine.contract.schema import BoundaryRule, ContractError, ForbiddenImportRule, RepoContract
from pristine.imports.edges import ImportEdge, SourceFile
from pristine.imports.repository.graph import repository_import_graph
from pristine.reports.findings import Finding, FindingKind, Severity

CHECK_ID = "DEP-7"

__all__ = ["CHECK", "CHECK_ID", "check_contract_boundaries", "isolated_group", "layer_index", "matches_glob"]


def isolated_group(path: str, pattern: str) -> str | None:
    parts = PurePosixPath(path).parts
    pattern_parts = PurePosixPath(pattern.rstrip("/")).parts
    if len(parts) <= len(pattern_parts):
        return None
    prefix = PurePosixPath(*parts[: len(pattern_parts)])
    return str(prefix) if prefix.full_match(pattern.rstrip("/")) else None


def _edge_boundary_finding(edge: ImportEdge, rule: BoundaryRule, rel_paths: dict[str, str]) -> Finding | None:
    if not matches_glob(rel_paths[edge.source], rule.source):
        return None
    if not any(matches_glob(rel_paths[edge.target], item) for item in rule.forbid):
        return None
    suffix = f"; {rule.reason}" if rule.reason else ""
    message = f"forbidden cross-boundary import of '{edge.target}'{suffix}"
    return Finding(edge.source, edge.line, CHECK_ID, Severity.ERROR, message)


def _boundary_findings(
    edges: list[ImportEdge], checked: set[str], rules: tuple[BoundaryRule, ...], rel_paths: dict[str, str]
) -> list[Finding]:
    checked_edges = [edge for edge in edges if edge.source in checked]
    return [
        finding
        for edge in checked_edges
        for rule in rules
        if (finding := _edge_boundary_finding(edge, rule, rel_paths)) is not None
    ]


def _edge_isolated_finding(edge: ImportEdge, pattern: str, rel_paths: dict[str, str]) -> Finding | None:
    source_feature = isolated_group(rel_paths[edge.source], pattern)
    target_feature = isolated_group(rel_paths[edge.target], pattern)
    if source_feature is None or target_feature is None or source_feature == target_feature:
        return None
    message = (
        f"isolated feature '{source_feature}' imports sibling feature '{target_feature}' ({edge.target}); "
        "extract shared contracts to a lower shared module"
    )
    return Finding(edge.source, edge.line, CHECK_ID, Severity.ERROR, message)


def _isolated_findings(
    edges: list[ImportEdge], checked: set[str], patterns: tuple[str, ...], rel_paths: dict[str, str]
) -> list[Finding]:
    checked_edges = [edge for edge in edges if edge.source in checked]
    return [
        finding
        for edge in checked_edges
        for pattern in patterns
        if (finding := _edge_isolated_finding(edge, pattern, rel_paths)) is not None
    ]


def _import_rule_finding(path: str, imported: str, line: int, rule: ForbiddenImportRule) -> Finding | None:
    if not module_matches(imported, rule.module):
        return None
    suffix = f"; {rule.reason}" if rule.reason else ""
    return Finding(path, line, CHECK_ID, Severity.ERROR, f"forbidden import '{imported}'{suffix}")


def _file_forbidden_findings(
    source: SourceFile, rules: tuple[ForbiddenImportRule, ...], rel_paths: dict[str, str]
) -> list[Finding]:
    rel = rel_paths[source.path]
    active = [rule for rule in rules if not any(matches_glob(rel, pattern) for pattern in rule.allow_in)]
    if not active:
        return []
    return [
        finding
        for imported, line in external_imports(source)
        for rule in active
        if (finding := _import_rule_finding(source.path, imported, line, rule)) is not None
    ]


def _forbidden_import_findings(
    sources: dict[str, SourceFile], checked: set[str], rules: tuple[ForbiddenImportRule, ...], rel_paths: dict[str, str]
) -> list[Finding]:
    if not rules:
        return []
    return [
        finding
        for path in sorted(checked)
        if (source := sources.get(path)) is not None
        for finding in _file_forbidden_findings(source, rules, rel_paths)
    ]


def _load_for_paths(paths: list[str]) -> tuple[RepoContract | None, Finding | None]:
    anchor = next((Path(path) for path in paths if Path(path).exists()), Path("."))
    try:
        return load_contract(anchor), None
    except ContractError as error:
        return None, Finding(error.path, 1, CHECK_ID, Severity.ERROR, error.message, FindingKind.VERIFICATION)


def check_contract_boundaries(paths: list[str]) -> list[Finding]:
    contract, error_finding = _load_for_paths(paths)
    if error_finding is not None:
        return [error_finding]
    if contract is None or not contract.has_architecture_rules:
        return []
    checked = set(paths)
    sources, edges = repository_import_graph(paths)
    all_paths = set(sources) | checked | {edge.source for edge in edges} | {edge.target for edge in edges}
    rel_paths = {path: contract_relative(path, contract.root_dir) for path in all_paths}
    return [
        *layer_findings(edges, checked, contract.layers, rel_paths),
        *_boundary_findings(edges, checked, contract.boundaries, rel_paths),
        *_isolated_findings(edges, checked, contract.isolated, rel_paths),
        *_forbidden_import_findings(sources, checked, contract.forbidden_imports, rel_paths),
        *ownership_findings(sources, checked, contract.ownership, rel_paths),
    ]


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Repository Architecture Contract",
    summary=(
        "Enforces optional pristine.toml or [tool.pristine] layers (direct and transitive one-way top-down flow), "
        "cross-boundary import restrictions, isolated sibling feature directories, forbidden module imports, "
        "and declarative ownership rules."
    ),
    run=check_contract_boundaries,
)
