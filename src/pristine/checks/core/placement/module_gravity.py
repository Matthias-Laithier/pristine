import os
from collections import defaultdict
from pathlib import Path, PurePosixPath

from pristine.checks.composition.directory_direction import is_ancestor
from pristine.checks.definitions import PathCheck
from pristine.contract import ContractError, RepoContract, contract_relative, load_contract, matches_glob
from pristine.files.path_roles import is_test_path
from pristine.imports.barrels import SCRIPT_INDEX_NAMES, is_pure_barrel
from pristine.imports.edges import ImportEdge
from pristine.imports.repository import repository_import_graph
from pristine.reports.findings import Finding, Severity

CHECK_ID = "STR-15"
SERVICES_DIRECTORY = "services"
SHARED_FOLDER_NAMES = frozenset({"shared", "common", "core", "lib", "types", "schemas", "hooks"})
ROOT_DIRS = frozenset({".", "src", "app", "packages", "apps"})
ENTRYPOINT_DIR_NAMES = frozenset({"cli", "cmd", "bin", "entrypoints"})
COMPOSITION_ROOT_NAMES = frozenset(
    {"main.py", "app.py", "cli.py", "registry.py", "App.tsx", "index.tsx", "__main__.py", "routes.py"}
    | {"router.ts", "router.tsx"}
)
SKIPPED_FILE_NAMES = COMPOSITION_ROOT_NAMES | {"__init__.py"} | SCRIPT_INDEX_NAMES


def _load_optional_contract(paths: list[str]) -> RepoContract | None:
    anchor = next((Path(path) for path in paths if os.path.exists(path)), Path("."))
    try:
        return load_contract(anchor)
    except ContractError:
        return None


def _matches_service_entry(path: str, entry: str, parent_parts: tuple[str, ...], root_dir: str | None) -> bool:
    cleaned = entry.strip().strip("/")
    if not cleaned:
        return False
    if "/" not in cleaned and "*" not in cleaned:
        return cleaned in parent_parts
    return matches_glob(contract_relative(path, root_dir), cleaned)


def _is_in_service_dir(path: str, parent_parts: tuple[str, ...], contract: RepoContract | None) -> bool:
    if SERVICES_DIRECTORY in parent_parts:
        return True
    if contract is None or not contract.service_dirs:
        return False
    return any(_matches_service_entry(path, entry, parent_parts, contract.root_dir) for entry in contract.service_dirs)


def _build_adjacency(edges: list[ImportEdge], test_paths: set[str]) -> tuple[dict[str, set[str]], dict[str, set[str]]]:
    incoming: dict[str, set[str]] = defaultdict(set)
    outgoing: dict[str, set[str]] = defaultdict(set)
    for edge in edges:
        if edge.source != edge.target and edge.source not in test_paths and edge.target not in test_paths:
            incoming[edge.target].add(edge.source)
            outgoing[edge.source].add(edge.target)
    return incoming, outgoing


def _production_importers(target: str, incoming: dict[str, set[str]], barrels: set[str]) -> set[str]:
    result, visited, pending = set[str](), {target}, list(incoming.get(target, ()))
    while pending:
        current = pending.pop()
        if current in visited:
            continue
        visited.add(current)
        if current in barrels:
            pending.extend(incoming.get(current, ()))
        else:
            result.add(current)
    return result


def _single_foreign_consumer(file_dir: str, importers: set[str]) -> str | None:
    if not importers:
        return None
    consumer_dirs = {os.path.dirname(importer) or "." for importer in importers}
    if len(consumer_dirs) != 1:
        return None
    consumer_dir = next(iter(consumer_dirs))
    if (
        consumer_dir in ROOT_DIRS
        or file_dir == consumer_dir
        or is_ancestor(file_dir, consumer_dir)
        or is_ancestor(consumer_dir, file_dir)
        or os.path.basename(consumer_dir).lower() in ENTRYPOINT_DIR_NAMES
        or all(os.path.basename(importer) in COMPOSITION_ROOT_NAMES for importer in importers)
    ):
        return None
    return consumer_dir


def _module_finding(
    path: str,
    incoming: dict[str, set[str]],
    outgoing: dict[str, set[str]],
    barrels: set[str],
    test_paths: set[str],
    contract: RepoContract | None,
) -> Finding | None:
    if path in test_paths or path in barrels or path not in incoming or os.path.basename(path) in SKIPPED_FILE_NAMES:
        return None
    file_dir = os.path.dirname(path) or "."
    if (consumer_dir := _single_foreign_consumer(file_dir, _production_importers(path, incoming, barrels))) is None:
        return None
    parent_parts = PurePosixPath(file_dir).parts if file_dir != "." else ()
    if _is_in_service_dir(path, parent_parts, contract):
        return None
    if file_dir not in ROOT_DIRS and os.path.basename(file_dir).lower() in SHARED_FOLDER_NAMES:
        msg = f"module '{path}' in shared folder is only imported by '{consumer_dir}'; move it into '{consumer_dir}' until a second feature needs it"
        return Finding(path, 1, CHECK_ID, Severity.WARNING, msg)
    if any(
        (t_dir := os.path.dirname(t) or ".") == file_dir or is_ancestor(file_dir, t_dir) for t in outgoing.get(path, ())
    ):
        return None
    msg = f"module '{path}' is never used locally and only imported by '{consumer_dir}'; move it into '{consumer_dir}'"
    return Finding(path, 1, CHECK_ID, Severity.WARNING, msg)


def check_module_gravity(paths: list[str]) -> list[Finding]:
    sources, edges = repository_import_graph(paths)
    if not edges:
        return []
    barrels = {path for path, source in sources.items() if is_pure_barrel(path, source.text)}
    test_paths = {path for path in sources if is_test_path(PurePosixPath(path))}
    incoming, outgoing = _build_adjacency(edges, test_paths)
    contract = _load_optional_contract(paths)
    findings = (
        _module_finding(path, incoming, outgoing, barrels, test_paths, contract)
        for path in sorted(set(paths))
        if path in sources
    )
    return [finding for finding in findings if finding is not None]


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Module Ownership and Gravity",
    summary=(
        "Production modules in shared folders or with zero local directory affinity whose only production "
        "importers live in a single distinct foreign feature directory. Tests, pure barrels, service "
        "directories, composition roots, and ancestor-descendant relationships are exempt."
    ),
    run=check_module_gravity,
)
