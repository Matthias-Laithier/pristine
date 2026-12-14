import re
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.security_hygiene.patterns import (
    CHECK_ID,
    error_finding,
    is_random_secret_context,
)
from pristine.clients.literals import string_content
from pristine.reports.findings import Finding, Severity
from pristine.syntax import parsing as sp
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.python_scopes import ancestors

STORAGE_SET_CALLEES = frozenset(
    {"localStorage.setItem", "sessionStorage.setItem", "window.localStorage.setItem", "window.sessionStorage.setItem"}
)
AUTH_STORAGE_KEY_RE = re.compile(
    r"(?:^|[._-])(?:access_?token|refresh_?token|id_?token|auth_?token|jwt|bearer|api_?key|secret|session_?token)(?:$|[._-])",
    re.IGNORECASE,
)
MIN_LISTENER_ARGS = 2
WEAK_HASH_ALGS = frozenset({"md5", "sha1"})
JWT_NONE_RE = re.compile(r"""algorithms\s*:\s*\[[^\]]*['"]none['"]""", re.IGNORECASE)
TLS_MSG = "disables TLS certificate verification ({}); keep TLS verification enabled"
JWT_MSG = "JWT configuration allows alg='none'; enforce a strict signature algorithm allowlist"
WEAK_HASH_MSG = "uses weak hash '{}' in security-sensitive context '{}'; use argon2/bcrypt/scrypt or SHA-256+"
STORAGE_MSG = "storing auth secret/token '{}' in Web Storage exposes it to XSS; use HttpOnly cookies instead"
POSTMSG_MSG = (
    "window 'message' listener does not check event.origin; validate event.origin against an explicit allowlist"
)
COOKIE_MSG = "cookie options explicitly disable '{}' (false); keep auth/session cookies httpOnly and secure"


def _hash_context(call: Node) -> str | None:
    for parent in ancestors(call):
        if parent.type in FUNCTION_KINDS:
            name = sp.script_function_name(parent) or sp.function_name(parent)
            return name if is_random_secret_context(name) else None
        if parent.type not in {"variable_declarator", "assignment_expression"}:
            continue
        field = "name" if parent.type == "variable_declarator" else "left"
        target = (sp.node_text(parent.child_by_field_name(field)) or "").rsplit(".", 1)[-1]
        if target and is_random_secret_context(target):
            return target
    return None


def _tls_and_cookie_pair_findings(parsed: sp.ParsedFile) -> Iterator[Finding]:
    for pair in parsed.nodes_of("pair"):
        key = (parsed.text_of(pair.child_by_field_name("key")) or "").strip("\"'")
        val = pair.child_by_field_name("value")
        if val is None or val.type != "false":
            continue
        if key == "rejectUnauthorized":
            yield error_finding(parsed.path, pair, TLS_MSG.format("rejectUnauthorized: false"))
        elif key in {"httpOnly", "secure"} and _in_cookie_call(pair):
            yield Finding(parsed.path, sp.line_of(pair), CHECK_ID, Severity.WARNING, COOKIE_MSG.format(key))


def _in_cookie_call(node: Node) -> bool:
    for parent in ancestors(node):
        if parent.type == "call_expression":
            return callee_of(parent).rsplit(".", 1)[-1] in {"cookie", "setCookie", "set"}
    return False


def _tls_env_findings(parsed: sp.ParsedFile) -> Iterator[Finding]:
    if "NODE_TLS_REJECT_UNAUTHORIZED" not in parsed.text:
        return
    for assign in parsed.nodes_of("assignment_expression"):
        left = parsed.text_of(assign.child_by_field_name("left")) or ""
        right = (parsed.text_of(assign.child_by_field_name("right")) or "").strip("\"'")
        if left.endswith("NODE_TLS_REJECT_UNAUTHORIZED") and right == "0":
            yield error_finding(parsed.path, assign, TLS_MSG.format("NODE_TLS_REJECT_UNAUTHORIZED=0"))


def _storage_finding(parsed: sp.ParsedFile, call: Node, callee: str, args: Node | None) -> Finding | None:
    if callee not in STORAGE_SET_CALLEES or args is None or not args.named_child_count:
        return None
    key = string_content(args.named_child(0))
    if key is not None and AUTH_STORAGE_KEY_RE.search(key) is not None:
        return Finding(parsed.path, sp.line_of(call), CHECK_ID, Severity.WARNING, STORAGE_MSG.format(key))
    return None


def _message_listener_finding(parsed: sp.ParsedFile, call: Node, callee: str, args: Node | None) -> Finding | None:
    if not callee.endswith("addEventListener") or args is None or args.named_child_count < MIN_LISTENER_ARGS:
        return None
    if string_content(args.named_child(0)) != "message":
        return None
    handler = args.named_child(1)
    if handler.type not in {"arrow_function", "function_expression"}:
        return None
    body_text = parsed.text_of(handler) or ""
    if ".origin" not in body_text and "origin" not in body_text:
        return Finding(parsed.path, sp.line_of(call), CHECK_ID, Severity.WARNING, POSTMSG_MSG)
    return None


def _create_hash_finding(parsed: sp.ParsedFile, call: Node, callee: str, args: Node | None) -> Finding | None:
    if not callee.endswith("createHash") or args is None or not args.named_child_count:
        return None
    alg = (string_content(args.named_child(0)) or "").lower()
    if alg in WEAK_HASH_ALGS and (ctx := _hash_context(call)) is not None:
        return error_finding(parsed.path, call, WEAK_HASH_MSG.format(alg, ctx))
    return None


def _script_call_findings(parsed: sp.ParsedFile, call: Node) -> Iterator[Finding]:
    callee, args = callee_of(call), call.child_by_field_name("arguments")
    args_text = parsed.text_of(args) or ""
    if "algorithms" in args_text and JWT_NONE_RE.search(args_text):
        yield error_finding(parsed.path, call, JWT_MSG)
    candidates = (
        _storage_finding(parsed, call, callee, args),
        _message_listener_finding(parsed, call, callee, args),
        _create_hash_finding(parsed, call, callee, args),
    )
    yield from (found for found in candidates if found is not None)


def scan_script_web_security(parsed: sp.ParsedFile) -> Iterator[Finding]:
    text = parsed.text
    if "rejectUnauthorized" in text or "httpOnly" in text or "secure" in text:
        yield from _tls_and_cookie_pair_findings(parsed)
    yield from _tls_env_findings(parsed)
    if not any(t in text for t in ("Storage.setItem", "addEventListener", "createHash", "algorithms")):
        return
    for call in parsed.nodes_of("call_expression"):
        yield from _script_call_findings(parsed, call)
