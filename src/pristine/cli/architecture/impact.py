import argparse
import sys
from dataclasses import dataclass
from pathlib import Path, PurePosixPath
lazy import json

from pristine.cli.architecture.graph import (
    EXIT_CLEAN,
    EXIT_THRESHOLD_EXCEEDED,
    EXIT_UNRESOLVED,
    EXIT_USAGE,
    contract_exclude_patterns,
    load_safe_contract,
    reverse_adjacency,
    reverse_closure,
)
from pristine.files.path_roles import is_test_path
lazy from pristine.files.discovery import discover_changed_files, discover_files
lazy from pristine.imports.edges import ImportEdge, SourceFile
lazy from pristine.imports.repository.graph import repository_import_graph
lazy from pristine.imports.repository.roots import repository_root

GLOBAL_CONFIG_NAMES = frozenset({"pyproject.toml", "package.json", "pristine.toml", "conftest.py", "Makefile"})
MIGRATION_DIRS = frozenset({"migrations", "alembic"})
PERCENT_SCALE = 100


@dataclass(frozen=True)
class ImpactReport:
    touched: tuple[str, ...]
    direct_dependents: tuple[str, ...]
    transitive_dependents: tuple[str, ...]
    total_production_files: int
    blast_radius_pct: float
    affected_features: tuple[str, ...]
    affected_tests: tuple[str, ...]
    global_impact: bool


def is_global_impact_path(path: str) -> bool:
    pure = PurePosixPath(path)
    name = pure.name
    if name in GLOBAL_CONFIG_NAMES or name.startswith(".env"):
        return True
    if name.startswith("tsconfig") and name.endswith(".json"):
        return True
    if is_test_path(pure):
        return False
    return not {part.lower() for part in pure.parts[:-1]}.isdisjoint(MIGRATION_DIRS)


def compute_impact(touched: list[str], sources: dict[str, SourceFile], edges: list[ImportEdge]) -> ImpactReport:
    touched_sorted = tuple(sorted(set(touched)))
    touched_set = set(touched_sorted)
    reverse = reverse_adjacency(edges)
    visited = reverse_closure(touched_sorted, reverse)
    closure = visited - touched_set
    direct_raw = {importer for path in touched_sorted for importer in reverse.get(path, ())} - touched_set
    test_flags = {path: is_test_path(PurePosixPath(path)) for path in (*sources, *visited)}
    direct = tuple(sorted(path for path in direct_raw if not test_flags[path]))
    transitive = tuple(sorted(path for path in closure if not test_flags[path]))
    total_prod = sum(1 for path in sources if not test_flags[path])
    blast_pct = round(len(transitive) * 100.0 / total_prod, 1) if total_prod else 0.0
    features = tuple(sorted({str(PurePosixPath(path).parent) for path in (*touched_sorted, *transitive)}))
    tests = tuple(sorted(path for path in visited if test_flags[path]))
    global_impact = any(is_global_impact_path(path) for path in touched_sorted)
    return ImpactReport(touched_sorted, direct, transitive, total_prod, blast_pct, features, tests, global_impact)


def _format_list(title: str, items: tuple[str, ...]) -> list[str]:
    if not items:
        return [f"{title}: 0"]
    return [f"{title}: {len(items)}", *(f"  - {item}" for item in items)]


def _exceeds_blast_radius(report: ImpactReport, max_blast_radius: int | None) -> bool:
    if max_blast_radius is None or report.total_production_files == 0:
        return False
    return len(report.transitive_dependents) * PERCENT_SCALE > max_blast_radius * report.total_production_files


def render_impact_text(report: ImpactReport, max_blast_radius: int | None) -> str:
    lines = [
        "Impact analysis",
        *_format_list("touched", report.touched),
        *_format_list("direct dependents", report.direct_dependents),
        (
            f"transitive dependents: {len(report.transitive_dependents)} / {report.total_production_files} "
            f"production files ({report.blast_radius_pct:.1f}%)"
        ),
        *(f"  - {item}" for item in report.transitive_dependents),
        f"affected features: {', '.join(report.affected_features) if report.affected_features else 'none'}",
        *_format_list("affected tests", report.affected_tests),
        f"global impact: {'yes' if report.global_impact else 'no'}",
    ]
    if _exceeds_blast_radius(report, max_blast_radius):
        lines.append(f"blast radius {report.blast_radius_pct:.1f}% exceeds max {max_blast_radius}%")
    return "\n".join(lines) + "\n"


def render_impact_json(report: ImpactReport) -> str:
    document = {
        "touched": list(report.touched),
        "direct_dependents": list(report.direct_dependents),
        "transitive_dependents": list(report.transitive_dependents),
        "transitive_dependent_count": len(report.transitive_dependents),
        "total_production_files": report.total_production_files,
        "blast_radius_pct": report.blast_radius_pct,
        "affected_features": list(report.affected_features),
        "affected_tests": list(report.affected_tests),
        "global_impact": report.global_impact,
    }
    return json.dumps(document, indent=2) + "\n"


def _workspace_root(paths: list[Path]) -> Path:
    anchor = next((path if path.is_dir() else path.parent for path in paths if path.exists()), Path("."))
    resolved = anchor.resolve()
    git_root = repository_root(resolved)
    if git_root is not None:
        return git_root
    cwd = Path.cwd().resolve()
    return Path(".") if resolved == cwd or resolved.is_relative_to(cwd) else anchor


def _resolve_touched(paths: list[Path], excludes: list[str], *, changed: bool, diff: str | None) -> list[str] | None:
    if changed or diff is not None:
        return discover_changed_files(paths, excludes, diff)
    return discover_files(paths, excludes)


def _emit_error(message: str, exit_code: int, *, as_json: bool) -> int:
    if as_json:
        sys.stdout.write(json.dumps({"error": message}, indent=2) + "\n")
    else:
        sys.stderr.write(f"pristine: {message}\n")
    return exit_code


def _emit_git_error(*, diff: str | None, as_json: bool) -> int:
    scope = f"--diff {diff}" if diff is not None else "--changed"
    return _emit_error(f"could not resolve git changes for {scope}", EXIT_UNRESOLVED, as_json=as_json)


def _render_output(report: ImpactReport, *, tests_only: bool, as_json: bool, max_blast_radius: int | None) -> str:
    if tests_only:
        if as_json:
            return json.dumps(list(report.affected_tests), indent=2) + "\n"
        return "\n".join(report.affected_tests) + ("\n" if report.affected_tests else "")
    return render_impact_json(report) if as_json else render_impact_text(report, max_blast_radius)


def _optional_str(value: object) -> str | None:
    return value if isinstance(value, str) else None


def _optional_int(value: object) -> int | None:
    return value if isinstance(value, int) and not isinstance(value, bool) else None


def run_impact(arguments: argparse.Namespace) -> int:
    paths = [item if isinstance(item, Path) else Path(str(item)) for item in getattr(arguments, "paths", [])]
    changed = bool(getattr(arguments, "changed", False))
    diff = _optional_str(getattr(arguments, "diff", None))
    tests_only = bool(getattr(arguments, "tests_only", False))
    as_json = bool(getattr(arguments, "json", False))
    max_blast_radius = _optional_int(getattr(arguments, "max_blast_radius", None))
    if not paths and not changed and diff is None:
        sys.stderr.write("pristine: provide at least one path, or pass --changed or --diff REF\n")
        return EXIT_USAGE
    anchor = next((path for path in paths if path.exists()), Path("."))
    contract, contract_error = load_safe_contract(anchor)
    if contract_error is not None:
        return _emit_error(contract_error.message, EXIT_USAGE, as_json=as_json)
    excludes = [*contract_exclude_patterns(contract), *list(getattr(arguments, "exclude", []))]
    touched = _resolve_touched(paths, excludes, changed=changed, diff=diff)
    if touched is None:
        return _emit_git_error(diff=diff, as_json=as_json)
    workspace_files = discover_files([_workspace_root(paths)], excludes)
    sources, edges = repository_import_graph(sorted({*touched, *workspace_files}))
    report = compute_impact(touched, sources, edges)
    sys.stdout.write(_render_output(report, tests_only=tests_only, as_json=as_json, max_blast_radius=max_blast_radius))
    return EXIT_THRESHOLD_EXCEEDED if _exceeds_blast_radius(report, max_blast_radius) else EXIT_CLEAN
