from collections.abc import Iterator
from pathlib import PurePosixPath

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, owned_nodes, subtree_nodes

SCOPE_BREAK = frozenset({"function_definition", "lambda"})
ROUTE_METHODS = frozenset({"get", "post", "put", "patch", "delete", "options", "head", "api_route", "route"})
BOUND_TOKENS = (".limit(", ".fetch(", ".first(", ".one(", ".scalar(", ".slice(")
STRICT_REPO_DIRS = frozenset({"repositories", "dal", "dao"})
REPO_DIRS = STRICT_REPO_DIRS | {"repos"}
SOURCE_ROOT_DIRS = frozenset({"src", "app", "apps", "packages", "backend", "server", "lib"})
REPO_FILENAMES = frozenset({"repository.py", "repositories.py", "repo.py"})
SESSION_RECEIVERS = frozenset({"session", "db", "db_session", "async_session", "sa_session"})
UNBOUNDED_ALL_MSG = "unbounded .all() query in a route handler can OOM on large tables; add .limit() / pagination"
REPO_COMMIT_MSG = (
    "repositories should call flush() and leave commit() to the service/unit-of-work boundary so multi-step "
    "operations remain atomic"
)


def is_repository_path(path: str) -> bool:
    parts = tuple(p.lower() for p in PurePosixPath(path.replace("\\", "/")).parts if p not in {"", "/"})
    if not parts:
        return False
    if parts[-1] in REPO_FILENAMES:
        return True
    dirs = parts[:-1]
    root_idx = max((i for i, part in enumerate(dirs) if part in SOURCE_ROOT_DIRS), default=-1)
    if root_idx >= 0:
        return bool(set(dirs[root_idx + 1 :]) & REPO_DIRS)
    return bool(set(dirs[-2:]) & STRICT_REPO_DIRS) or (bool(dirs) and dirs[-1] == "repos")


def _unwrap_expr(node: Node | None) -> Node | None:
    while node is not None and node.type in {"await", "parenthesized_expression"} and node.named_children:
        node = node.named_children[0]
    return node


def _is_route_handler(dec_def: Node) -> Node | None:
    fn = dec_def.child_by_field_name("definition")
    body = None if fn is None or fn.type != "function_definition" else fn.child_by_field_name("body")
    if body is None:
        return None
    for child in dec_def.named_children:
        expr = child.named_children[0] if child.type == "decorator" and child.named_children else None
        callee = callee_of(expr) if expr is not None and expr.type == "call" else ""
        if "." in callee and callee.rsplit(".", 1)[-1] in ROUTE_METHODS:
            return body
    return None


def _is_bounded_text(text: str) -> bool:
    return any(tok in text for tok in BOUND_TOKENS)


def _expr_uses_unbounded_var(parsed: ParsedFile, expr: Node, unbounded_vars: set[str]) -> bool:
    if not unbounded_vars:
        return False
    return any(n.type == "identifier" and (parsed.text_of(n) or "") in unbounded_vars for n in subtree_nodes(expr))


def _is_unbounded_query_expr(parsed: ParsedFile, expr: Node | None, unbounded_vars: set[str]) -> bool:
    inner = _unwrap_expr(expr)
    if inner is None:
        return False
    text = parsed.text_of(inner) or ""
    if _is_bounded_text(text):
        return False
    if "select(" in text or ".query(" in text:
        return True
    if inner.type == "identifier":
        return text in unbounded_vars
    return inner.type == "call" and _expr_uses_unbounded_var(parsed, inner, unbounded_vars)


def _update_query_vars(parsed: ParsedFile, node: Node, unbounded_vars: set[str]) -> None:
    left = node.child_by_field_name("left")
    if left is None or left.type != "identifier" or (var := parsed.text_of(left)) is None:
        return
    if _is_unbounded_query_expr(parsed, node.child_by_field_name("right"), unbounded_vars):
        unbounded_vars.add(var)
    else:
        unbounded_vars.discard(var)


def _route_all_findings(parsed: ParsedFile, body: Node, check_id: str) -> Iterator[Finding]:
    unbounded_vars: set[str] = set()
    for node in owned_nodes(body, SCOPE_BREAK):
        if node.type == "assignment":
            _update_query_vars(parsed, node, unbounded_vars)
            continue
        fn = node.child_by_field_name("function") if node.type == "call" else None
        if fn is None or fn.type != "attribute" or parsed.text_of(fn.child_by_field_name("attribute")) != "all":
            continue
        if _is_unbounded_query_expr(parsed, fn.child_by_field_name("object"), unbounded_vars):
            yield Finding(parsed.path, line_of(node), check_id, Severity.WARNING, UNBOUNDED_ALL_MSG)


def unbounded_route_all_findings(parsed: ParsedFile, check_id: str) -> Iterator[Finding]:
    text = parsed.text
    if ".all(" not in text or ("sqlalchemy" not in text and "sqlmodel" not in text):
        return
    for dec_def in parsed.nodes_of("decorated_definition"):
        if (body := _is_route_handler(dec_def)) is not None:
            yield from _route_all_findings(parsed, body, check_id)


def repository_commit_findings(parsed: ParsedFile, check_id: str) -> Iterator[Finding]:
    if ".commit(" not in parsed.text or not is_repository_path(parsed.path):
        return
    for call in parsed.nodes_of("call"):
        fn = call.child_by_field_name("function")
        if fn is None or fn.type != "attribute" or parsed.text_of(fn.child_by_field_name("attribute")) != "commit":
            continue
        obj_text = parsed.text_of(fn.child_by_field_name("object")) or ""
        if obj_text.rsplit(".", 1)[-1].lstrip("_") in SESSION_RECEIVERS:
            yield Finding(parsed.path, line_of(call), check_id, Severity.WARNING, REPO_COMMIT_MSG)
