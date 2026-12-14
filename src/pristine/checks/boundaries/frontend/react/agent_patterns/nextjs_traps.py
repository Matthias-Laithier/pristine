import re
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.reports.findings import Finding, Severity
from pristine.syntax import parsing as sp
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.python_scopes import ancestors

NEXT_NAV_CALLEES = frozenset({"redirect", "permanentRedirect", "notFound"})
CLIENT_SECRET_ENV_RE = re.compile(
    r"\b((?:NEXT_PUBLIC|VITE)_[A-Z0-9_]*(?:SECRET|PRIVATE|PASSWORD|TOKEN|DATABASE_URL|API_KEY|SIGNING_KEY)[A-Z0-9_]*)\b"
)
SAFE_PUBLIC_KEY_WORDS = ("PUBLISHABLE", "PUBLIC_KEY", "ANON_KEY", "TURNSTILE", "RECAPTCHA", "POSTHOG", "SENTRY")
REDIRECT_TRY_MSG = (
    "Next.js '{}()' throws an internal control-flow error; calling it inside try/catch breaks navigation — "
    "move it outside try or re-throw it"
)
CLIENT_ENV_EXPOSURE_MSG = (
    "client-exposed env var '{}' leaks a secret into the browser bundle; move it to server-only code "
    "without the NEXT_PUBLIC_/VITE_ prefix"
)


def _imports_next_navigation(parsed: sp.ParsedFile) -> bool:
    if "next/navigation" not in parsed.text:
        return False
    return any(
        (parsed.text_of(imp.child_by_field_name("source")) or "").strip("\"'") == "next/navigation"
        for imp in parsed.nodes_of("import_statement")
    )


def _inside_try_with_catch(node: Node) -> bool:
    child = node
    for parent in ancestors(node):
        if parent.type in FUNCTION_KINDS:
            return False
        if parent.type == "try_statement":
            body = parent.child_by_field_name("body")
            handler = parent.child_by_field_name("handler")
            return handler is not None and body is not None and child == body
        child = parent
    return False


def _redirect_in_try_findings(parsed: sp.ParsedFile, check_id: str) -> Iterator[Finding]:
    if not _imports_next_navigation(parsed) or "try" not in parsed.text:
        return
    for call in parsed.nodes_of("call_expression"):
        callee = jn.callee_text(parsed, call)
        if callee in NEXT_NAV_CALLEES and _inside_try_with_catch(call):
            yield Finding(parsed.path, sp.line_of(call), check_id, Severity.ERROR, REDIRECT_TRY_MSG.format(callee))


def _is_exposed_secret_prop(prop: str) -> bool:
    if not prop.startswith(("NEXT_PUBLIC_", "VITE_")):
        return False
    return not any(safe in prop for safe in SAFE_PUBLIC_KEY_WORDS) and CLIENT_SECRET_ENV_RE.fullmatch(prop) is not None


def _client_secret_env_findings(parsed: sp.ParsedFile, check_id: str) -> Iterator[Finding]:
    text = parsed.text
    if "NEXT_PUBLIC_" not in text and "VITE_" not in text:
        return
    reported: set[tuple[int, str]] = set()
    for node in parsed.nodes_of("member_expression"):
        prop = parsed.text_of(node.child_by_field_name("property")) or ""
        if not _is_exposed_secret_prop(prop):
            continue
        key = (sp.line_of(node), prop)
        if key not in reported:
            reported.add(key)
            yield Finding(parsed.path, key[0], check_id, Severity.ERROR, CLIENT_ENV_EXPOSURE_MSG.format(prop))


def nextjs_trap_findings(parsed: sp.ParsedFile, check_id: str) -> Iterator[Finding]:
    yield from _redirect_in_try_findings(parsed, check_id)
    yield from _client_secret_env_findings(parsed, check_id)
