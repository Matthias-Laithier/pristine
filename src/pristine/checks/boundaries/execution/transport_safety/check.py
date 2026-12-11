from collections.abc import Iterator

from pristine.checks.boundaries.execution.transport_safety.resources import python_managed_findings, unwrap_parens
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors

CHECK_ID = "SAFE-19"
TLS_KEYWORDS = frozenset({"verify", "ssl"})
TLS_ROOTS = frozenset({"httpx", "requests", "aiohttp", "urllib", "urllib3", "ssl"})
CONNECTORS = frozenset({"Client", "AsyncClient", "Session", "ClientSession", "TCPConnector"})
HTTP_METHODS = frozenset({"get", "post", "put", "patch", "delete", "head", "options", "request"})
RESOURCE_TOKENS = ("open(", "NamedTemporaryFile", "Popen", ".acquire(")
TLS_FIX = "keep TLS certificate verification enabled and configure trusted CA certificates instead"


def _may_violate_transport_safety(parsed: ParsedFile) -> bool:
    if parsed.is_test:
        return False
    text = parsed.text
    if parsed.language != "python":
        return parsed.language in SCRIPT_LANGUAGES and "rejectUnauthorized" in text and "false" in text
    return (
        ("False" in text and ("verify" in text or "ssl" in text))
        or ("httpx" in text and "Client" in text)
        or ("aiohttp" in text and "ClientSession" in text)
        or any(token in text for token in RESOURCE_TOKENS)
    )


def _python_tls_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    has_tls = any(target.partition(".")[0] in TLS_ROOTS for target in bindings.values())
    for kw in parsed.nodes_of("keyword_argument"):
        name, val = parsed.text_of(kw.child_by_field_name("name")), unwrap_parens(kw.child_by_field_name("value"))
        if name not in TLS_KEYWORDS or val is None or val.type != "false":
            continue
        stops = {"call", "expression_statement", "function_definition"}
        call = next((h for h in ancestors(kw) if h.type in stops), None)
        if call is None or call.type != "call":
            continue
        raw = callee_of(call)
        qual, tail = qualified_callee(raw, bindings) or raw, raw.rsplit(".", 1)[-1]
        if qual.partition(".")[0] in TLS_ROOTS or tail in CONNECTORS or (has_tls and tail in HTTP_METHODS):
            msg = f"disables TLS certificate verification ('{name}=False'); {TLS_FIX}"
            yield Finding(parsed.path, line_of(kw), CHECK_ID, Severity.ERROR, msg)


def check_transport_safety(parsed: ParsedFile) -> list[Finding]:
    if parsed.is_test:
        return []
    if parsed.language in SCRIPT_LANGUAGES:
        msg = f"disables TLS certificate verification ('rejectUnauthorized: false'); {TLS_FIX}"
        return [
            Finding(parsed.path, line_of(p), CHECK_ID, Severity.ERROR, msg)
            for p in parsed.nodes_of("pair")
            if (parsed.text_of(p.child_by_field_name("key")) or "").strip("\"'") == "rejectUnauthorized"
            and (v := p.child_by_field_name("value")) is not None
            and v.type == "false"
        ]
    if parsed.language != "python":
        return []
    bindings, text = import_bindings(parsed), parsed.text
    tls = (
        list(_python_tls_findings(parsed, bindings)) if "False" in text and ("verify" in text or "ssl" in text) else []
    )
    return [*tls, *python_managed_findings(parsed, CHECK_ID, bindings)]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Transport and Resource Safety",
    summary=(
        "Disabled TLS verification (Python HTTP/TLS verify=False / ssl=False, JS/TS rejectUnauthorized: false), "
        "unmanaged Python HTTP clients (httpx.Client, httpx.AsyncClient, aiohttp.ClientSession), and bare open(), "
        "tempfile.NamedTemporaryFile(), subprocess.Popen(), or *.acquire() calls inside functions without a context "
        "manager, ExitStack, return/yield, attribute storage, or try...finally cleanup. Tests are exempt."
    ),
    run=requiring(_may_violate_transport_safety, check_transport_safety),
)
