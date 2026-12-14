from collections.abc import Iterator

from pristine.checks.boundaries.data_flow.security_hygiene.patterns import CHECK_ID, DECLARATION_SUFFIXES
from pristine.checks.boundaries.data_flow.security_hygiene.python import scan_python_defaults_and_errors
from pristine.checks.boundaries.data_flow.security_hygiene.python_crypto import scan_python_crypto
from pristine.checks.boundaries.data_flow.security_hygiene.python_paths import scan_python_paths
from pristine.checks.boundaries.data_flow.security_hygiene.python_web import scan_python_web_security
from pristine.checks.boundaries.data_flow.security_hygiene.script.crypto import scan_script_crypto
from pristine.checks.boundaries.data_flow.security_hygiene.script.errors import scan_script_defaults_and_errors
from pristine.checks.boundaries.data_flow.security_hygiene.script.paths import scan_script_paths
from pristine.checks.boundaries.data_flow.security_hygiene.script.web import scan_script_web_security
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile
from pristine.syntax.python_calls import import_bindings

PYTHON_HINTS = (
    "getenv",
    "environ",
    "BaseSettings",
    "HTTPException",
    "Response",
    "jsonify",
    "make_response",
    "format_exc",
    "==",
    "!=",
    "random",
    "Path",
    "join",
    "jwt",
    "verify=",
    "ssl=",
    "extractall",
    "md5",
    "sha1",
    "set_cookie",
)
SCRIPT_HINTS = (
    "process.env",
    "catch",
    "==",
    "!=",
    "Math.random",
    "join",
    "resolve",
    "rejectUnauthorized",
    "NODE_TLS_REJECT_UNAUTHORIZED",
    "Storage.setItem",
    "addEventListener",
    "createHash",
    "httpOnly",
    "secure",
    "algorithms",
)


def _may_have_security_hygiene_issue(parsed: ParsedFile) -> bool:
    if parsed.is_test or parsed.path.endswith(DECLARATION_SUFFIXES):
        return False
    text = parsed.text
    if parsed.language == "python":
        return any(token in text for token in PYTHON_HINTS)
    if parsed.language in SCRIPT_LANGUAGES:
        return any(token in text for token in SCRIPT_HINTS)
    return False


def _scan_python(parsed: ParsedFile) -> Iterator[Finding]:
    bindings = import_bindings(parsed)
    yield from scan_python_defaults_and_errors(parsed, bindings)
    yield from scan_python_crypto(parsed, bindings)
    yield from scan_python_paths(parsed, bindings)
    yield from scan_python_web_security(parsed, bindings)


def _scan_script(parsed: ParsedFile) -> Iterator[Finding]:
    yield from scan_script_defaults_and_errors(parsed)
    yield from scan_script_crypto(parsed)
    yield from scan_script_paths(parsed)
    yield from scan_script_web_security(parsed)


def check_security_hygiene(parsed: ParsedFile) -> list[Finding]:
    if parsed.language == "python":
        return sorted(_scan_python(parsed), key=lambda finding: finding.line)
    if parsed.language in SCRIPT_LANGUAGES:
        return sorted(_scan_script(parsed), key=lambda finding: finding.line)
    return []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Security Boundary Hygiene",
    summary=(
        "High-precision security boundary defects in production Python and JS/TS/JSX/TSX: hardcoded fallback secret "
        "defaults on env reads or BaseSettings, raw exception or traceback exposure in HTTP error responses, "
        "non-constant-time secret comparisons and non-cryptographic randomness for security tokens, and unvalidated "
        "path traversal joins in route handlers. Tests, conftest.py, and .d.ts files are exempt."
    ),
    run=requiring(_may_have_security_hygiene_issue, check_security_hygiene),
)
