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
SHARED_FOLDER_NAMES = frozenset({"shared", "common", "core", "lib", "types", "schemas", "hooks", "components"})
ROOT_DIRS = frozenset({".", "src", "app", "packages", "apps"})
ENTRYPOINT_DIR_NAMES = frozenset({"cli", "cmd", "bin", "entrypoints"})
COMPOSITION_ROOT_NAMES = frozenset(
    {
        "main.py",
        "app.py",
        "cli.py",
        "registry.py",
        "App.tsx",
        "index.tsx",
        "__main__.py",
        "routes.py",
        "router.ts",
        "router.tsx",
    }
)
SKIPPED_FILE_NAMES = COMPOSITION_ROOT_NAMES | {"__init__.py"} | SCRIPT_INDEX_NAMES


def _load_optional_contract(paths: list[str]) -> RepoContract | None:
    anchor = next((Path(path) for path in paths if Path(path).exists()), Path("."))
    try:
        return load_contract(anchor)
    except ContractError:
        return None


def _in_configured_service_dir(path: str, entry: str, root_dir: str | None) -> bool:
    cleaned = entry.strip().strip("/")
    if not cleaned:
        return False
    if "/" not in cleaned and "*" not in cleaned:
        return cleaned in PurePosixPath(path).parent.parts
    return matches_glob(contract_relative(path, root_dir), cleaned)


def _is_in_service_dir(path: str, contract: RepoContract | None) -> bool:
    if SERVICES_DIRECTORY in PurePosixPath(path).parent.parts:
        return True
    if contract is None:
        return False
    return any(_in_configured_service_dir(path, entry, contract.root_dir) for entry in contract.service_dirs)


def _are_related(first: str, second: str) -> bool:
    return first == second or is_ancestor(first, second) or is_ancestor(second, first)


def _build_adjacency(edges: list[ImportEdge]) -> tuple[dict[str, set[str]], dict[str, set[str]]]:
    incoming: dict[str, set[str]] = defaultdict(set)
    outgoing: dict[str, set[str]] = defaultdict(set)
    for edge in edges:
        if edge.source == edge.target:
            continue
        if is_test_path(PurePosixPath(edge.source)) or is_test_path(PurePosixPath(edge.target)):
            continue
        incoming[edge.target].add(edge.source)
        outgoing[edge.source].add(edge.target)
    return incoming, outgoing


def _production_importers(target: str, incoming: dict[str, set[str]], barrels: set[str]) -> set[str]:
    result: set[str] = set()
    visited = {target}
    pending = list(incoming.get(target, ()))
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


def _has_local_outgoing(path: str, directory: str, outgoing: dict[str, set[str]]) -> bool:
    for target in outgoing.get(path, ()):
        target_dir = str(PurePosixPath(target).parent)
        if target_dir == directory or is_ancestor(directory, target_dir):
            return True
    return False


def _single_foreign_consumer(path: str, importers: set[str]) -> str | None:
    if not importers:
        return None
    consumer_dirs = {str(PurePosixPath(importer).parent) for importer in importers}
    if len(consumer_dirs) != 1:
        return None
    consumer_dir = next(iter(consumer_dirs))
    file_dir = str(PurePosixPath(path).parent)
    if consumer_dir in ROOT_DIRS or _are_related(file_dir, consumer_dir):
        return None
    if PurePosixPath(consumer_dir).name.lower() in ENTRYPOINT_DIR_NAMES:
        return None
    if all(PurePosixPath(importer).name in COMPOSITION_ROOT_NAMES for importer in importers):
        return None
    return consumer_dir


def _module_finding(
    path: str,
    incoming: dict[str, set[str]],
    outgoing: dict[str, set[str]],
    barrels: set[str],
    contract: RepoContract | None,
) -> Finding | None:
    pure = PurePosixPath(path)
    if is_test_path(pure) or path in barrels or pure.name in SKIPPED_FILE_NAMES:
        return None
    if _is_in_service_dir(path, contract):
        return None
    importers = _production_importers(path, incoming, barrels)
    consumer_dir = _single_foreign_consumer(path, importers)
    if consumer_dir is None:
        return None
    file_dir = str(pure.parent)
    if file_dir not in ROOT_DIRS and pure.parent.name.lower() in SHARED_FOLDER_NAMES:
        message = (
            f"module '{path}' in shared folder is only imported by '{consumer_dir}'; "
            f"move it into '{consumer_dir}' until a second feature needs it"
        )
        return Finding(path, 1, CHECK_ID, Severity.WARNING, message)
    if _has_local_outgoing(path, file_dir, outgoing):
        return None
    message = (
        f"module '{path}' is never used locally and only imported by '{consumer_dir}'; move it into '{consumer_dir}'"
    )
    return Finding(path, 1, CHECK_ID, Severity.WARNING, message)


def check_module_gravity(paths: list[str]) -> list[Finding]:
    checked = set(paths)
    contract = _load_optional_contract(paths)
    sources, edges = repository_import_graph(paths)
    barrels = {path for path, source in sources.items() if is_pure_barrel(path, source.text)}
    incoming, outgoing = _build_adjacency(edges)
    findings = (
        _module_finding(path, incoming, outgoing, barrels, contract) for path in sorted(checked) if path in sources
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
