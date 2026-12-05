import re
from pathlib import Path, PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import heads
from pristine.clients.libraries import PYTHON_CLIENTS, PYTHON_ENTRY_POINTS, SCRIPT_CLIENTS, SCRIPT_ENTRY_POINTS
from pristine.clients.tables import ClientTable, client_table, library_names
from pristine.contract import ContractError, contract_relative, load_contract
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile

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
PYTHON_CLIENT_HEAD_SET = frozenset(heads(PYTHON_ALL_TARGETS, "."))
SCRIPT_CLIENT_HEADS = heads((*SCRIPT_CLIENTS, *SCRIPT_ENTRY_POINTS), "/")
SCRIPT_CLIENT_HEAD_SET = frozenset(SCRIPT_CLIENT_HEADS)
SCRIPT_CLIENT_SOURCE_RE = re.compile(
    r"""['"`](?:""" + "|".join(re.escape(head) for head in SCRIPT_CLIENT_HEADS) + r""")['"`/]"""
)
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
    if parsed.is_test:
        return True
    location = parsed.pure_path
    name = location.name
    return (
        name in COMPOSITION_ROOT_NAMES
        or name.endswith(".d.ts")
        or ".stories." in name
        or (SERVICES_DIRECTORY in parsed.path and SERVICES_DIRECTORY in location.parent.parts)
    )


def _matches_python_binding(parsed: ParsedFile, value: str, table: ClientTable) -> bool:
    if (tails := PYTHON_REQUIRED_TAILS.get(value)) is not None:
        return not parsed.is_ascii or any(tail in parsed.text for tail in tails)
    return value in PYTHON_ALL_TARGETS or table.package_of(value, PYTHON_ALL_TARGETS) is not None


def _from_import_matches(parsed: ParsedFile, stmt: Node, table: ClientTable) -> bool:
    module = stmt.child_by_field_name("module_name")
    if module is None or module.type != "dotted_name":
        return False
    mod_text = parsed.text_of(module) or ""
    if mod_text.partition(".")[0] not in PYTHON_CLIENT_HEAD_SET:
        return False
    if mod_text in PYTHON_ALL_TARGETS or table.package_of(mod_text, PYTHON_ALL_TARGETS) is not None:
        return True
    for name in stmt.children_by_field_name("name"):
        raw = (
            parsed.text_of(name.child_by_field_name("name")) if name.type == "aliased_import" else parsed.text_of(name)
        )
        if _matches_python_binding(parsed, f"{mod_text}.{raw or ''}", table):
            return True
    return False


def _plain_import_matches(parsed: ParsedFile, stmt: Node, table: ClientTable) -> bool:
    for name in stmt.children_by_field_name("name"):
        if name.type == "aliased_import":
            value = parsed.text_of(name.child_by_field_name("name")) or parsed.text_of(name) or ""
        else:
            value = (parsed.text_of(name) or "").partition(".")[0]
        if value.partition(".")[0] in PYTHON_CLIENT_HEAD_SET and _matches_python_binding(parsed, value, table):
            return True
    return False


def _may_import_python_client(parsed: ParsedFile, table: ClientTable) -> bool:
    by_type = parsed.nodes_by_type
    return any(_from_import_matches(parsed, stmt, table) for stmt in by_type.get("import_from_statement", ())) or any(
        _plain_import_matches(parsed, stmt, table) for stmt in by_type.get("import_statement", ())
    )


def _may_import_script_client(parsed: ParsedFile) -> bool:
    by_type = parsed.nodes_by_type
    for stmt in by_type.get("import_statement", ()):
        module = (parsed.text_of(stmt.child_by_field_name("source")) or "").strip("'\"`")
        if module.split("/", 1)[0] in SCRIPT_CLIENT_HEAD_SET:
            return True
    if "import" in by_type or "require" in parsed.text:
        return SCRIPT_CLIENT_SOURCE_RE.search(parsed.text) is not None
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
