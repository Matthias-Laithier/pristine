import re

lazy from tree_sitter import Node

from pristine.clients.literals import string_content
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "SAFE-38"
MIN_PAIR_WORDS = 2
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
BROWSER_CLIENT_PATHS = ("/apps/web/", "/frontend/", "/client/", "/components/", "/hooks/", "/pages/")
SERVER_IMPORT_SPECIFIERS = frozenset({"node:crypto", "crypto", "express", "fastify", "hono", "next/server"})
WORD_SPLIT = re.compile(r"[A-Z]+(?=[A-Z][a-z]|[^A-Za-z]|$)|[A-Z]?[a-z]+|\d+")
SAFE_PREFIXES = frozenset({"has", "is", "redact", "mask", "sanitize", "scrub"})

SECRET_ENV_END_WORDS = frozenset({"secret", "password", "passwd", "token"})
SECRET_ENV_PAIRS = frozenset(
    {
        ("api", "key"),
        ("private", "key"),
        ("jwt", "secret"),
        ("signing", "key"),
        ("auth", "key"),
        ("encryption", "key"),
        ("client", "secret"),
        ("secret", "key"),
        ("signing", "secret"),
        ("webhook", "secret"),
    }
)
SECRET_ENV_COMPOUNDS = frozenset(
    {
        "apikey",
        "privatekey",
        "jwtsecret",
        "signingkey",
        "authkey",
        "encryptionkey",
        "clientsecret",
        "secretkey",
    }
)

COMPARISON_SECRET_END_WORDS = frozenset({"secret", "hmac"})
AMBIGUOUS_COMPARE_WORDS = frozenset({"signature", "digest"})
NON_CRYPTO_COMPARE_PREFIXES = frozenset(
    {"file", "link", "type", "func", "function", "method", "call", "cache", "content"}
)
ROTATION_COMPARE_PREFIXES = frozenset({"stale", "prev", "previous", "cached", "prior", "last"})
COMPARISON_SECRET_PAIRS = frozenset(
    {
        ("api", "key"),
        ("webhook", "secret"),
        ("webhook", "signature"),
        ("hmac", "digest"),
        ("hmac", "signature"),
        ("auth", "token"),
        ("access", "token"),
        ("csrf", "token"),
        ("session", "token"),
        ("signing", "key"),
        ("password", "hash"),
        ("expected", "token"),
        ("expected", "signature"),
        ("expected", "digest"),
        ("secret", "key"),
        ("client", "secret"),
        ("bearer", "token"),
        ("refresh", "token"),
        ("verify", "token"),
        ("reset", "token"),
    }
)
COMPARISON_SECRET_COMPOUNDS = frozenset(
    {
        "apikey",
        "webhooksecret",
        "authtoken",
        "accesstoken",
        "csrftoken",
        "sessiontoken",
        "signingkey",
        "passwordhash",
        "expectedtoken",
        "expectedsignature",
        "secretkey",
        "clientsecret",
    }
)

RANDOM_SECRET_WORDS = frozenset({"token", "secret", "password", "passwd", "nonce", "otp", "csrf", "salt"})
RANDOM_SECRET_PAIRS = frozenset(
    {
        ("api", "key"),
        ("session", "id"),
        ("reset", "code"),
        ("verify", "code"),
        ("verification", "code"),
    }
)


def split_identifier_words(name: str) -> tuple[str, ...]:
    return tuple(match.group(0).lower() for match in WORD_SPLIT.finditer(name))


def is_secret_env_key(name: str) -> bool:
    words = split_identifier_words(name)
    if not words or words[0] in SAFE_PREFIXES:
        return False
    if words[-1] in SECRET_ENV_END_WORDS or words[-1] in SECRET_ENV_COMPOUNDS:
        return True
    return len(words) >= MIN_PAIR_WORDS and (words[-2], words[-1]) in SECRET_ENV_PAIRS


def is_comparison_secret_name(name: str) -> bool:
    words = split_identifier_words(name)
    if not words or words[0] in SAFE_PREFIXES:
        return False
    if (
        words[-1] in AMBIGUOUS_COMPARE_WORDS
        and len(words) >= MIN_PAIR_WORDS
        and words[-2] in NON_CRYPTO_COMPARE_PREFIXES
    ):
        return False
    if words[-1] in COMPARISON_SECRET_END_WORDS or words[-1] in COMPARISON_SECRET_COMPOUNDS:
        return True
    return len(words) >= MIN_PAIR_WORDS and (words[-2], words[-1]) in COMPARISON_SECRET_PAIRS


def is_rotation_compare_name(name: str) -> bool:
    words = split_identifier_words(name)
    return bool(words) and words[0] in ROTATION_COMPARE_PREFIXES


def is_random_secret_context(name: str) -> bool:
    words = split_identifier_words(name)
    if not words:
        return False
    if any(word in RANDOM_SECRET_WORDS for word in words):
        return True
    return any((words[i], words[i + 1]) in RANDOM_SECRET_PAIRS for i in range(len(words) - 1))


def error_finding(path: str, node: Node, message: str) -> Finding:
    return Finding(path, line_of(node), CHECK_ID, Severity.ERROR, message)


def _imports_server_runtime(parsed: ParsedFile) -> bool:
    if not any(spec in parsed.text for spec in SERVER_IMPORT_SPECIFIERS):
        return False
    for stmt in parsed.nodes_of("import_statement"):
        if string_content(stmt.child_by_field_name("source")) in SERVER_IMPORT_SPECIFIERS:
            return True
    for call in parsed.nodes_of("call_expression"):
        if callee_of(call) != "require":
            continue
        args = call.child_by_field_name("arguments")
        first = args.named_child(0) if args is not None and args.named_child_count else None
        if string_content(first) in SERVER_IMPORT_SPECIFIERS:
            return True
    return False


def is_browser_client_file(parsed: ParsedFile) -> bool:
    normalized = "/" + parsed.path.replace("\\", "/").lstrip("/")
    if normalized.endswith((".tsx", ".jsx")):
        return True
    if "/api/" in normalized or not any(segment in normalized for segment in BROWSER_CLIENT_PATHS):
        return False
    return not _imports_server_runtime(parsed)
