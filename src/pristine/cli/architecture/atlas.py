import argparse
import json
import sys
from collections import Counter
from dataclasses import dataclass
from pathlib import Path, PurePosixPath

from pristine.cli.architecture.graph import (
    EXIT_CLEAN,
    EXIT_USAGE,
    condensed_layers,
    contract_exclude_patterns,
    directory_graph,
    load_safe_contract,
    scoped_graph,
)
from pristine.contract import RepoContract
from pristine.imports.edges import ImportEdge

TOP_HUB_LIMIT = 10


@dataclass(frozen=True)
class HubMetric:
    path: str
    in_degree: int
    out_degree: int


@dataclass(frozen=True)
class ArchitectureMap:
    production_files: int
    test_files: int
    directories: int
    edges: int
    directory_layers: tuple[tuple[str, ...], ...]
    top_hubs: tuple[HubMetric, ...]
    cycles: tuple[tuple[str, ...], ...]
    contract: dict[str, object] | None


def compute_hubs(prod_files: list[str], prod_edges: list[ImportEdge]) -> tuple[HubMetric, ...]:
    in_degree: Counter[str] = Counter()
    out_degree: Counter[str] = Counter()
    for source, target in {(edge.source, edge.target) for edge in prod_edges}:
        out_degree[source] += 1
        in_degree[target] += 1
    ranked = sorted(
        (path for path in prod_files if in_degree[path] > 0),
        key=lambda path: (-in_degree[path], -out_degree[path], path),
    )
    return tuple(HubMetric(path, in_degree[path], out_degree[path]) for path in ranked[:TOP_HUB_LIMIT])


def contract_summary(contract: RepoContract) -> dict[str, object] | None:
    if contract.source_path is None:
        return None
    return {
        "source": contract.source_path,
        "exclude": list(contract.exclude),
        "service_dirs": list(contract.service_dirs),
        "layers": list(contract.layers),
        "isolated": list(contract.isolated),
        "boundaries": len(contract.boundaries),
        "forbidden_imports": len(contract.forbidden_imports),
    }


def build_map(target: Path, contract: RepoContract) -> ArchitectureMap:
    excludes = contract_exclude_patterns(contract)
    prod_files, test_files, prod_edges = scoped_graph(target, excludes)
    dir_graph = directory_graph(prod_files, prod_edges)
    layers, cycles = condensed_layers(dir_graph)
    distinct_dirs = {str(PurePosixPath(path).parent) for path in prod_files}
    return ArchitectureMap(
        production_files=len(prod_files),
        test_files=len(test_files),
        directories=len(distinct_dirs),
        edges=len(prod_edges),
        directory_layers=tuple(tuple(layer) for layer in layers),
        top_hubs=compute_hubs(prod_files, prod_edges),
        cycles=tuple(tuple(cycle) for cycle in cycles),
        contract=contract_summary(contract),
    )


def _format_contract_entry(key: str, value: object) -> str | None:
    if not isinstance(value, list) or not value:
        return None
    separator = " -> " if key == "layers" else ", "
    joined = separator.join(str(item) for item in value)
    return f"  {key}: {joined}"


def _contract_lines(summary: dict[str, object] | None) -> list[str]:
    if summary is None:
        return ["Contract: none"]
    lines = [f"Contract ({summary['source']}):"]
    for key in ("layers", "service_dirs", "isolated", "exclude"):
        entry = _format_contract_entry(key, summary[key])
        if entry is not None:
            lines.append(entry)
    lines.append(f"  boundaries: {summary['boundaries']}, forbidden_imports: {summary['forbidden_imports']}")
    return lines


def render_map_text(atlas: ArchitectureMap) -> str:
    lines = [
        "Architecture map",
        (
            f"counts: {atlas.production_files} production files, {atlas.test_files} test files, "
            f"{atlas.directories} directories, {atlas.edges} edges"
        ),
        "",
        "Directory layers (top -> down):" if atlas.directory_layers else "Directory layers: none",
        *(f"  L{index}: {', '.join(layer)}" for index, layer in enumerate(atlas.directory_layers)),
        "",
        "Top hubs (highest fan-in):" if atlas.top_hubs else "Top hubs: none",
        *(f"  - {hub.path} (in: {hub.in_degree}, out: {hub.out_degree})" for hub in atlas.top_hubs),
        "",
        "Directory cycles:" if atlas.cycles else "Directory cycles: none",
        *(f"  - {' <-> '.join(cycle)}" for cycle in atlas.cycles),
        "",
        *_contract_lines(atlas.contract),
    ]
    return "\n".join(lines) + "\n"


def render_map_json(atlas: ArchitectureMap) -> str:
    document = {
        "counts": {
            "production_files": atlas.production_files,
            "test_files": atlas.test_files,
            "directories": atlas.directories,
            "edges": atlas.edges,
        },
        "directory_layers": [list(layer) for layer in atlas.directory_layers],
        "top_hubs": [
            {"path": hub.path, "in_degree": hub.in_degree, "out_degree": hub.out_degree} for hub in atlas.top_hubs
        ],
        "cycles": [list(cycle) for cycle in atlas.cycles],
        "contract": atlas.contract,
    }
    return json.dumps(document, indent=2) + "\n"


def run_map(arguments: argparse.Namespace) -> int:
    raw_path = getattr(arguments, "path", Path("."))
    target = raw_path if isinstance(raw_path, Path) else Path(str(raw_path))
    as_json = bool(getattr(arguments, "json", False))
    if not target.is_dir():
        sys.stderr.write(f"pristine: not a directory: {target}\n")
        return EXIT_USAGE
    contract, error = load_safe_contract(target)
    if error is not None or contract is None:
        message = error.message if error is not None else "could not load contract"
        sys.stderr.write(f"pristine: {message}\n")
        return EXIT_USAGE
    atlas = build_map(target, contract)
    sys.stdout.write(render_map_json(atlas) if as_json else render_map_text(atlas))
    return EXIT_CLEAN
