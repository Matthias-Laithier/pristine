import re
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.security_hygiene.patterns import (
    CHECK_ID,
    error_finding,
    is_random_secret_context,
)
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, function_name, line_of, node_text
from pristine.syntax.python_calls import keyword_values, qualified_callee
from pristine.syntax.python_scopes import ancestors

WEAK_HASH_CALLS = frozenset({"hashlib.md5", "hashlib.sha1"})
TLS_CLIENTS = frozenset({"requests", "httpx", "aiohttp", "urllib3"})
JWT_NONE_RE = re.compile(r"""['"]none['"]""", re.IGNORECASE)
JWT_VERIFY_FALSE_RE = re.compile(r"""['"]verify_signature['"]\s*:\s*False""")
JWT_MSG = (
    "JWT decode disables signature verification or allows alg='none'; verify signatures with an explicit allowlist"
)
TLS_MSG = "HTTP request disables TLS certificate verification ({}=False); keep TLS verification enabled"
EXTRACTALL_MSG = (
    "archive .extractall() without filter='data' or member path validation is vulnerable to Zip/Tar Slip path traversal"
)
WEAK_HASH_MSG = "uses weak hash '{}()' in security-sensitive context '{}'; use argon2/bcrypt/scrypt or SHA-256+"
COOKIE_MSG = "set_cookie() explicitly sets {}=False; keep auth/session cookies Secure and HttpOnly"


def _call_kws(call: Node) -> dict[str, Node]:
    args = call.child_by_field_name("arguments")
    return {} if args is None else keyword_values(args.named_children)


def _hash_context(call: Node) -> str | None:
    for parent in ancestors(call):
        if parent.type == "function_definition":
            name = function_name(parent)
            return name if is_random_secret_context(name) else None
        if parent.type != "assignment":
            continue
        target = (node_text(parent.child_by_field_name("left")) or "").rsplit(".", 1)[-1]
        if target and is_random_secret_context(target):
            return target
    return None


def _jwt_finding(parsed: ParsedFile, call: Node, q: str, kws: dict[str, Node]) -> Finding | None:
    if not (q.endswith("jwt.decode") or callee_of(call).endswith("jwt.decode")):
        return None
    opts_text = parsed.text_of(kws.get("options")) or ""
    algs_text = parsed.text_of(kws.get("algorithms")) or ""
    verify = kws.get("verify")
    bad = (
        (verify is not None and verify.type == "false")
        or JWT_VERIFY_FALSE_RE.search(opts_text) is not None
        or JWT_NONE_RE.search(algs_text) is not None
    )
    return error_finding(parsed.path, call, JWT_MSG) if bad else None


def _tls_finding(parsed: ParsedFile, call: Node, q: str, kws: dict[str, Node], *, has_http: bool) -> Finding | None:
    if not has_http and q.partition(".")[0] not in TLS_CLIENTS:
        return None
    for key in ("verify", "ssl"):
        val = kws.get(key)
        if val is not None and val.type == "false":
            return error_finding(parsed.path, call, TLS_MSG.format(key))
    return None


def _extractall_finding(parsed: ParsedFile, call: Node, kws: dict[str, Node], *, has_archive: bool) -> Finding | None:
    if not has_archive or not callee_of(call).endswith(".extractall") or "filter" in kws:
        return None
    return error_finding(parsed.path, call, EXTRACTALL_MSG)


def _weak_hash_finding(parsed: ParsedFile, call: Node, q: str, kws: dict[str, Node]) -> Finding | None:
    if q not in WEAK_HASH_CALLS:
        return None
    used = kws.get("usedforsecurity")
    if used is not None and used.type == "false":
        return None
    ctx = _hash_context(call)
    return None if ctx is None else error_finding(parsed.path, call, WEAK_HASH_MSG.format(q, ctx))


def _cookie_findings(parsed: ParsedFile, call: Node, kws: dict[str, Node]) -> Iterator[Finding]:
    if not callee_of(call).endswith(".set_cookie"):
        return
    for key in ("httponly", "secure"):
        val = kws.get(key)
        if val is not None and val.type == "false":
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, COOKIE_MSG.format(key))


def _call_web_findings(
    parsed: ParsedFile, call: Node, bindings: dict[str, str], *, has_http: bool, has_archive: bool
) -> Iterator[Finding]:
    q = qualified_callee(callee_of(call), bindings) or callee_of(call)
    kws = _call_kws(call)
    candidates = (
        _jwt_finding(parsed, call, q, kws),
        _tls_finding(parsed, call, q, kws, has_http=has_http),
        _extractall_finding(parsed, call, kws, has_archive=has_archive),
        _weak_hash_finding(parsed, call, q, kws),
    )
    yield from (found for found in candidates if found is not None)
    yield from _cookie_findings(parsed, call, kws)


def scan_python_web_security(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    text = parsed.text
    if not any(tok in text for tok in ("jwt", "verify=", "ssl=", "extractall", "md5", "sha1", "set_cookie")):
        return
    roots = {v.partition(".")[0] for v in bindings.values()}
    has_http, has_archive = bool(roots & TLS_CLIENTS), bool(roots & {"tarfile", "zipfile"})
    for call in parsed.nodes_of("call"):
        yield from _call_web_findings(parsed, call, bindings, has_http=has_http, has_archive=has_archive)
