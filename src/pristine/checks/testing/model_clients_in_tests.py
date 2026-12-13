import re
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import heads, mentions_any
from pristine.clients.libraries import PYTHON_MODEL_CLIENTS, SCRIPT_MODEL_CLIENTS
from pristine.clients.literals import string_content
from pristine.clients.script_imports import binding_targets, import_bindings, is_type_only_import
from pristine.clients.tables import client_table, library_names
from pristine.files.path_roles import PYTEST_CONFTEST, is_test_file
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, compact_text, line_of, node_text
from pristine.syntax.python_calls import import_bindings as python_import_bindings
from pristine.syntax.python_calls import keyword_values, qualified_callee
from pristine.syntax.python_strings import is_constant_string

CHECK_ID = "TEST-5"
MENTIONS_CLIENTS = mentions_any(
    {"python": heads(PYTHON_MODEL_CLIENTS), **dict.fromkeys(SCRIPT_LANGUAGES, heads(SCRIPT_MODEL_CLIENTS, "/"))}
)
MODEL_SURFACE = re.compile(
    r"\.(chat|fim|embeddings|ocr|agents|conversations|classifiers|messages|responses|completions)\.\w+|\.generate_content\b"
)
PYTHON_ENV_READERS = frozenset({"os.getenv", "os.environ.get"})
SCRIPT_ENVIRONMENTS = frozenset({"process.env", "import.meta.env"})
CONSTRUCTING_KINDS = {"new_expression": "constructor", "call_expression": "function"}
IMPLICIT_ENV_PY_CLIENTS = frozenset(
    {"openai.OpenAI", "openai.AsyncOpenAI", "anthropic.Anthropic", "anthropic.AsyncAnthropic"}
    | {"mistralai.Mistral", "mistralai.client.Mistral", "cohere.Client", "cohere.ClientV2", "cohere.AsyncClient"}
)
PY_LOCAL_CLIENT_KWS = frozenset({"base_url", "http_client", "server_url", "client", "async_client"})
SCRIPT_LOCAL_CLIENT_KEYS = frozenset({"baseURL", "fetch", "serverURL", "httpClient"})


def is_within(module: str, packages: tuple[str, ...], separator: str) -> bool:
    return any(module == package or module.startswith(package + separator) for package in packages)


def all_environment_reads(reads: list[tuple[bool, str | None]]) -> tuple[bool, str | None]:
    return bool(reads) and all(is_env for is_env, _ in reads), next((key for _, key in reads if key is not None), None)


def python_key_name(node: Node | None) -> str | None:
    return (node_text(node) or "").strip("'\"") if node is not None and is_constant_string(node) else None


def read_python_key(value: Node, bindings: dict[str, str], assigned: dict[str, list[Node]]) -> tuple[bool, str | None]:
    if value.type == "identifier":
        reads = [
            read_python_key(src, bindings, assigned)
            for src in assigned.get(node_text(value) or "", [])
            if src.type != "identifier"
        ]
        return all_environment_reads(reads)
    if value.type == "subscript":
        container = value.child_by_field_name("value")
        is_read = container is not None and qualified_callee(node_text(container) or "", bindings) == "os.environ"
        return is_read, python_key_name(value.child_by_field_name("subscript"))
    arguments = value.child_by_field_name("arguments")
    if value.type != "call" or arguments is None:
        return False, None
    return qualified_callee(callee_of(value), bindings) in PYTHON_ENV_READERS, python_key_name(
        next(iter(arguments.named_children), None)
    )


def _is_implicit_py_live_client(qualified: str, arguments: Node | None) -> bool:
    if qualified not in IMPLICIT_ENV_PY_CLIENTS:
        return False
    args = [] if arguments is None else arguments.named_children
    if any(a.type != "keyword_argument" for a in args):
        return False
    kws = keyword_values(args)
    return "api_key" not in kws and kws.keys().isdisjoint(PY_LOCAL_CLIENT_KWS)


def python_live_clients(source: ParsedFile) -> Iterator[tuple[int, str | None]]:
    bindings = python_import_bindings(source)
    assigned: dict[str, list[Node]] = {}
    for node in source.nodes_of("assignment"):
        if (value := node.child_by_field_name("right")) is not None:
            assigned.setdefault(source.text_of(node.child_by_field_name("left")) or "", []).append(value)
    for call in source.nodes_of("call"):
        qualified = qualified_callee(callee_of(call), bindings) or ""
        if not is_within(qualified, PYTHON_MODEL_CLIENTS, "."):
            continue
        arguments = call.child_by_field_name("arguments")
        key = None if arguments is None else keyword_values(arguments.named_children).get("api_key")
        if key is not None and (read := read_python_key(key, bindings, assigned))[0]:
            yield line_of(call), read[1]
        elif key is None and _is_implicit_py_live_client(qualified, arguments):
            yield line_of(call), None


def script_env_key(value: Node, declared: dict[str, list[Node]]) -> tuple[bool, str | None]:
    if value.type in {"identifier", "shorthand_property_identifier"}:
        return all_environment_reads([script_env_key(src, {}) for src in declared.get(node_text(value) or "", [])])
    container = (
        value.child_by_field_name("object") if value.type in {"member_expression", "subscript_expression"} else None
    )
    if container is None or compact_text(container) not in SCRIPT_ENVIRONMENTS:
        return False, None
    key = value.child_by_field_name("property") or value.child_by_field_name("index")
    return True, (node_text(key) or "").strip("\"'`") or None


def script_api_key(call: Node) -> Node | None:
    arguments = call.child_by_field_name("arguments")
    options = next(iter(arguments.named_children), None) if arguments is not None else None
    for entry in () if options is None or options.type != "object" else options.named_children:
        if entry.type == "shorthand_property_identifier" and node_text(entry) == "apiKey":
            return entry
        if entry.type == "pair" and node_text(entry.child_by_field_name("key")) == "apiKey":
            return entry.child_by_field_name("value")
    return None


def _is_implicit_script_live_client(call: Node) -> bool:
    if call.type != "new_expression":
        return False
    arguments = call.child_by_field_name("arguments")
    options = next(iter(arguments.named_children), None) if arguments is not None else None
    if options is None:
        return True
    if options.type != "object" or any(e.type == "spread_element" for e in options.named_children):
        return False
    keys = {
        node_text(e if e.type == "shorthand_property_identifier" else e.child_by_field_name("key"))
        for e in options.named_children
        if e.type in {"shorthand_property_identifier", "pair"}
    }
    return "apiKey" not in keys and keys.isdisjoint(SCRIPT_LOCAL_CLIENT_KEYS)


def script_live_clients(source: ParsedFile) -> Iterator[tuple[int, str | None]]:
    clients = {
        local
        for stmt in source.nodes_of("import_statement")
        if not is_type_only_import(stmt)
        and is_within(string_content(stmt.child_by_field_name("source")) or "", SCRIPT_MODEL_CLIENTS, "/")
        for binding in import_bindings(stmt)
        for local, _ in binding_targets(binding, "")
    }
    declared: dict[str, list[Node]] = {}
    for decl in source.nodes_of("variable_declarator"):
        if (value := decl.child_by_field_name("value")) is not None:
            declared.setdefault(source.text_of(decl.child_by_field_name("name")) or "", []).append(value)
    for call in source.nodes_of(*CONSTRUCTING_KINDS):
        callee = source.text_of(call.child_by_field_name(CONSTRUCTING_KINDS[call.type])) or ""
        if callee.split(".")[0] not in clients:
            continue
        key = script_api_key(call)
        if key is not None and (read := script_env_key(key, declared))[0]:
            yield line_of(call), read[1]
        elif key is None and _is_implicit_script_live_client(call):
            yield line_of(call), None


def check_model_clients_in_tests(parsed: ParsedFile) -> list[Finding]:
    location = parsed.pure_path
    is_test = (
        parsed.is_test
        and (is_test_file(location) or location.name == PYTEST_CONFTEST)
        and "evals" not in location.parts
    )
    table = client_table(parsed.language) if is_test else None
    if table is None or not MENTIONS_CLIENTS(parsed) or not MODEL_SURFACE.search(parsed.text):
        return []
    clients = table.model_clients(parsed)
    reader = python_live_clients if parsed.language == "python" else script_live_clients
    first = next(reader(parsed), None) if clients else None
    if first is None:
        return []
    label = "an API key" if first[1] is None else f"the {first[1]} key"
    message = (
        f"test calls a real model through {library_names(clients)} with {label} from the "
        "environment; replace the model with a fake that returns scripted outputs, and measure model quality with "
        "evals (make eval)"
    )
    return [Finding(parsed.path, first[0], CHECK_ID, Severity.WARNING, message)]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Live Model Clients in Tests",
    summary=(
        "Test files constructing a real LLM SDK client (Python openai, anthropic, mistralai Mistral, "
        "google.generativeai, cohere; JS/TS openai, @anthropic-ai/sdk, @mistralai/mistralai) whose API key "
        "argument reads the environment, with a model API in use. Evals and type-only imports are exempt."
    ),
    run=check_model_clients_in_tests,
)
