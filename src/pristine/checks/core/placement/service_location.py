from pathlib import Path, PurePath

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import heads
from pristine.clients.libraries import PYTHON_CLIENTS, PYTHON_ENTRY_POINTS, SCRIPT_CLIENTS, SCRIPT_ENTRY_POINTS
from pristine.clients.tables import ClientTable, client_table, library_names
from pristine.contract import ContractError, contract_relative, load_contract
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile
from pristine.syntax.python_calls import import_bindings

CHECK_ID = "STR-6"
PYTHON_ALL_TARGETS = frozenset((*PYTHON_CLIENTS, *PYTHON_ENTRY_POINTS))
PYTHON_TARGET_PREFIXES = frozenset(
    ".".join(parts[:end])
    for name in PYTHON_ALL_TARGETS
    for parts in (name.split("."),)
    for end in range(1, len(parts) + 1)
)
PYTHON_REQUIRED_TAILS = {
    prefix: tuple(
        dict.fromkeys(name.rsplit(".", 1)[-1] for name in PYTHON_ALL_TARGETS if name.startswith(f"{prefix}."))
    )
    for prefix in PYTHON_TARGET_PREFIXES - PYTHON_ALL_TARGETS
}
SCRIPT_CLIENT_HEADS = heads((*SCRIPT_CLIENTS, *SCRIPT_ENTRY_POINTS), "/")
SCRIPT_CLIENT_HEAD_SET = frozenset(SCRIPT_CLIENT_HEADS)
SERVICES_DIRECTORY = "services"
COMPOSITION_ROOT_NAMES = frozenset(
    {"main.py", "__main__.py", "app.py", "main.ts", "index.ts", "server.ts", "main.js", "index.js", "server.js"}
)


def _matches_service_dir(path: str, entry: str, root_dir: str | None) -> bool:
    cleaned = entry.strip().strip("/")
    if not cleaned:
        return False
    if "/" not in cleaned and "*" not in cleaned:
        return cleaned in PurePath(path).parent.parts
    rel = PurePath(contract_relative(path, root_dir))
    return rel.full_match(cleaned) or rel.full_match(f"{cleaned}/**")


def is_in_service_dir(path: str) -> bool:
    if SERVICES_DIRECTORY in PurePath(path).parent.parts:
        return True
    try:
        contract = load_contract(Path(path))
    except ContractError:
        return False
    return any(_matches_service_dir(path, entry, contract.root_dir) for entry in contract.service_dirs)


def _is_locally_exempt(parsed: ParsedFile) -> bool:
    location = parsed.pure_path
    name = location.name
    return (
        parsed.is_test
        or name in COMPOSITION_ROOT_NAMES
        or SERVICES_DIRECTORY in location.parent.parts
        or name.endswith(".d.ts")
        or ".stories." in name
    )


def _matches_python_binding(parsed: ParsedFile, value: str, table: ClientTable) -> bool:
    if (tails := PYTHON_REQUIRED_TAILS.get(value)) is not None:
        return not parsed.is_ascii or any(tail in parsed.text for tail in tails)
    return value in PYTHON_ALL_TARGETS or table.package_of(value, PYTHON_ALL_TARGETS) is not None


def _may_import_python_client(parsed: ParsedFile, table: ClientTable) -> bool:
    by_type = parsed.nodes_by_type
    if "import_statement" not in by_type and "import_from_statement" not in by_type:
        return False
    return any(_matches_python_binding(parsed, value, table) for value in import_bindings(parsed).values())


def _may_import_script_client(parsed: ParsedFile) -> bool:
    by_type = parsed.nodes_by_type
    for stmt in by_type.get("import_statement", ()):
        module = (parsed.text_of(stmt.child_by_field_name("source")) or "").strip("'\"`")
        if module.split("/", 1)[0] in SCRIPT_CLIENT_HEAD_SET:
            return True
    if "import" in by_type or "require" in parsed.text:
        return any(token in parsed.text for token in SCRIPT_CLIENT_HEADS)
    return False


def _may_import_client(parsed: ParsedFile, table: ClientTable) -> bool:
    if parsed.language == "python":
        return _may_import_python_client(parsed, table)
    return _may_import_script_client(parsed)


def check_service_location(parsed: ParsedFile) -> list[Finding]:
    table = client_table(parsed.language)
    if table is None or _is_locally_exempt(parsed) or not _may_import_client(parsed, table):
        return []
    clients = table.clients(parsed)
    if not clients or is_in_service_dir(parsed.path):
        return []
    message = (
        f"imports external-system client library {library_names(clients)} outside a services/ folder; "
        "wrap it in a service under services/ and build it in the composition root"
    )
    return [Finding(parsed.path, min(client.line for client in clients), CHECK_ID, Severity.WARNING, message)]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Service Placement",
    summary=(
        "Files importing an external-system client library (HTTP, cloud SDK, database, broker, LLM, mail) outside "
        "a services/ folder. Tests, composition roots, and type-only imports are exempt."
    ),
    run=check_service_location,
)
