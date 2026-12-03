import argparse
import json
import sys
from collections import defaultdict
from dataclasses import dataclass
from pathlib import Path, PurePosixPath

from pristine.cli.architecture.graph import EXIT_CLEAN, EXIT_USAGE, scoped_graph
from pristine.files.path_roles import CACHE_DIRECTORIES, VENDORED_DIRECTORIES, holds_test_material
from pristine.imports.cycles import cyclic_components
from pristine.imports.edges import ImportEdge

CONTRACT_FILENAME = "pristine.toml"
SERVICE_DIR_NAMES = frozenset({"services", "adapters", "clients", "integrations"})
COMMON_LAYER_NAMES = (
    "api",
    "routes",
    "routers",
    "web",
    "cli",
    "services",
    "application",
    "domain",
    "core",
    "models",
    "db",
    "infra",
    "storage",
)
COMMON_LAYER_RANK = {name: index for index, name in enumerate(COMMON_LAYER_NAMES)}
ISOLATED_CANDIDATES = ("src/features", "features", "src/modules", "modules")
EXCLUDE_CANDIDATES = ("generated", "dist", "build")
MIN_ISOLATED_SUBDIRS = 2
MIN_LAYER_PATH = 2


@dataclass(frozen=True)
class InferredContract:
    exclude: tuple[str, ...]
    service_dirs: tuple[str, ...]
    layers: tuple[str, ...]
    isolated: tuple[str, ...]


def _is_inspected_dir(name: str) -> bool:
    return (
        not name.startswith(".")
        and name not in VENDORED_DIRECTORIES
        and name not in CACHE_DIRECTORIES
        and not holds_test_material(name)
    )


def detect_service_dirs(target: Path) -> tuple[str, ...]:
    found: set[str] = set()
    for _, directories, _ in target.walk():
        directories[:] = [name for name in directories if _is_inspected_dir(name)]
        found.update(name for name in directories if name in SERVICE_DIR_NAMES)
    return tuple(sorted(found))


def _visible_subdir_count(directory: Path) -> int:
    if not directory.is_dir():
        return 0
    return sum(1 for child in directory.iterdir() if child.is_dir() and _is_inspected_dir(child.name))


def detect_isolated(target: Path) -> tuple[str, ...]:
    return tuple(
        f"{candidate}/*"
        for candidate in ISOLATED_CANDIDATES
        if _visible_subdir_count(target / candidate) >= MIN_ISOLATED_SUBDIRS
    )


def detect_excludes(target: Path) -> tuple[str, ...]:
    return tuple(f"{name}/**" for name in EXCLUDE_CANDIDATES if (target / name).is_dir())


def _layer_name_for_path(path: str) -> str | None:
    parts = PurePosixPath(path).parent.parts
    return next((part for part in reversed(parts) if part in COMMON_LAYER_RANK), None)


def _layer_dag(prod_edges: list[ImportEdge]) -> dict[str, list[str]]:
    raw: dict[str, set[str]] = defaultdict(set)
    for edge in prod_edges:
        source_layer = _layer_name_for_path(edge.source)
        target_layer = _layer_name_for_path(edge.target)
        if source_layer is not None and target_layer is not None and source_layer != target_layer:
            raw[source_layer].add(target_layer)
            raw.setdefault(target_layer, set())
    graph = {node: sorted(children) for node, children in raw.items()}
    cyclic_nodes = {node for component in cyclic_components(graph) for node in component}
    return {
        node: [child for child in children if child not in cyclic_nodes]
        for node, children in graph.items()
        if node not in cyclic_nodes
    }


def _best_layer_from(node: str, graph: dict[str, list[str]], memo: dict[str, list[str]]) -> list[str]:
    if node in memo:
        return memo[node]
    children = graph.get(node, [])
    if not children:
        memo[node] = [node]
        return memo[node]
    best_tail = min(
        (_best_layer_from(child, graph, memo) for child in children),
        key=lambda path: (-len(path), COMMON_LAYER_RANK[path[0]]),
    )
    memo[node] = [node, *best_tail]
    return memo[node]


def infer_layers(prod_edges: list[ImportEdge]) -> tuple[str, ...]:
    dag = _layer_dag(prod_edges)
    if not dag:
        return ()
    memo: dict[str, list[str]] = {}
    candidates = [_best_layer_from(node, dag, memo) for node in sorted(dag, key=COMMON_LAYER_RANK.__getitem__)]
    longest = min(candidates, key=lambda path: (-len(path), COMMON_LAYER_RANK[path[0]]))
    return tuple(longest) if len(longest) >= MIN_LAYER_PATH else ()


def _format_toml_list(items: tuple[str, ...]) -> str:
    return "[" + ", ".join(json.dumps(item) for item in items) + "]"


def render_contract_toml(inferred: InferredContract) -> str:
    entries = (
        ("exclude", inferred.exclude),
        ("service_dirs", inferred.service_dirs),
        ("layers", inferred.layers),
        ("isolated", inferred.isolated),
    )
    lines = [f"{key} = {_format_toml_list(values)}" for key, values in entries if values]
    if not lines:
        lines = [f"{key} = []" for key, _ in entries]
    return "\n".join(lines) + "\n"


def infer_contract(target: Path) -> InferredContract:
    excludes = detect_excludes(target)
    _, _, prod_edges = scoped_graph(target, list(excludes))
    return InferredContract(
        exclude=excludes,
        service_dirs=detect_service_dirs(target),
        layers=infer_layers(prod_edges),
        isolated=detect_isolated(target),
    )


def run_init(arguments: argparse.Namespace) -> int:
    raw_path = getattr(arguments, "path", Path("."))
    target = raw_path if isinstance(raw_path, Path) else Path(str(raw_path))
    write = bool(getattr(arguments, "write", False))
    force = bool(getattr(arguments, "force", False))
    if not target.is_dir():
        sys.stderr.write(f"pristine: not a directory: {target}\n")
        return EXIT_USAGE
    rendered = render_contract_toml(infer_contract(target))
    if not write:
        sys.stdout.write(rendered)
        return EXIT_CLEAN
    destination = target / CONTRACT_FILENAME
    if destination.exists() and not force:
        sys.stderr.write(f"pristine: {destination} already exists; pass --force to overwrite\n")
        return EXIT_USAGE
    destination.write_text(rendered, encoding="utf-8")
    sys.stdout.write(f"wrote {destination}\n")
    return EXIT_CLEAN
