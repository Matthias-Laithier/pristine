from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, line_of, owned_nodes, subtree_nodes

CHECK_ID = "SAFE-32"
LOOP_KINDS = ("for_statement", "for_in_statement", "while_statement")
SCRIPT_STOP = FUNCTION_KINDS | {"generator_function", "for_statement", "for_in_statement", "while_statement"}
PRISMA_METHODS = frozenset(
    {"findUnique", "findUniqueOrThrow", "findFirst", "findFirstOrThrow", "findMany", "count", "aggregate"}
)
PRISMA_MIN_PARTS = 3
SQL_RECEIVERS = frozenset({"pool", "client", "db", "tx", "conn", "connection"})
REDIS_METHODS = frozenset({"get", "hget", "hgetall", "exists", "smembers", "mget"})
DRIZZLE_PREFIXES = ("db.select(", "tx.select(", "this.db.select(", "this.tx.select(")
FETCH_CALLEES = frozenset({"fetch", "globalThis.fetch", "window.fetch"})
ROUTE_PATH_PARTS = frozenset(
    {"api", "route", "routes", "controller", "controllers", "handler", "handlers", "endpoint", "endpoints"}
)
HTTP_HANDLER_NAMES = frozenset({"GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"})
ROUTER_METHODS = frozenset({"get", "post", "put", "patch", "delete", "all", "use"})


def _is_bound_id(item: Node) -> bool:
    if item.type not in {"identifier", "shorthand_property_identifier_pattern"}:
        return False
    parent = item.parent
    return parent is None or parent.type != "pair_pattern" or item != parent.child_by_field_name("key")


def _collect_bound_ids(parsed: ParsedFile, node: Node | None) -> set[str]:
    if node is None:
        return set()
    return {
        name
        for item in subtree_nodes(node)
        if _is_bound_id(item) and (name := parsed.text_of(item)) is not None and name != "_"
    }


def _while_body_vars(parsed: ParsedFile, body: Node | None) -> set[str]:
    if body is None:
        return set()
    return {
        name
        for stmt in body.named_children
        if stmt.type in {"lexical_declaration", "variable_declaration"}
        for decl in stmt.named_children
        if decl.type == "variable_declarator"
        for name in _collect_bound_ids(parsed, decl.child_by_field_name("name"))
    }


def _loop_vars(parsed: ParsedFile, loop: Node) -> frozenset[str]:
    if loop.type == "for_in_statement":
        return frozenset(_collect_bound_ids(parsed, loop.child_by_field_name("left")))
    if loop.type == "for_statement":
        init = loop.child_by_field_name("initializer")
        names: set[str] = (
            set()
            if init is None
            else {
                n
                for decl in subtree_nodes(init)
                if decl.type == "variable_declarator"
                for n in _collect_bound_ids(parsed, decl.child_by_field_name("name"))
            }
        )
        return frozenset(names)
    cond_names = _collect_bound_ids(parsed, loop.child_by_field_name("condition"))
    return frozenset(cond_names | _while_body_vars(parsed, loop.child_by_field_name("body")))


def _is_ref_node(node: Node) -> bool:
    if node.type == "shorthand_property_identifier":
        return True
    if node.type != "identifier":
        return False
    parent = node.parent
    if parent is None:
        return True
    if parent.type == "member_expression" and node == parent.child_by_field_name("property"):
        return False
    return not (parent.type == "pair" and node == parent.child_by_field_name("key"))


def _refs_loop_var(parsed: ParsedFile, node: Node, targets: frozenset[str]) -> bool:
    text = parsed.text_of(node) or ""
    if not any(target in text for target in targets):
        return False
    return any(_is_ref_node(item) and parsed.text_of(item) in targets for item in subtree_nodes(node))


def _prisma_parts(callee: str) -> tuple[str, str] | None:
    parts = callee.split(".")
    if len(parts) < PRISMA_MIN_PARTS or parts[-1] not in PRISMA_METHODS:
        return None
    root = parts[-3].lower()
    return (parts[-2], parts[-1]) if (root in {"prisma", "tx", "db"} or root.endswith("prisma")) else None


def _classify_member_call(callee: str) -> tuple[str, Severity] | None:
    receiver, dot, method = callee.rpartition(".")
    base = receiver.rsplit(".", 1)[-1].lower() if dot else ""
    if method == "query" and base in SQL_RECEIVERS:
        return ("SQL query", Severity.ERROR)
    if method in REDIS_METHODS and (base == "redis" or base.endswith(("redis", "redisclient"))):
        return ("Redis single-key read", Severity.ERROR)
    return None


def _classify_awaited_call(call: Node) -> tuple[str, Severity] | None:
    callee = callee_of(call)
    if callee in FETCH_CALLEES:
        return ("HTTP fetch() waterfall", Severity.WARNING)
    if any(callee.startswith(prefix) for prefix in DRIZZLE_PREFIXES):
        return ("Drizzle select query", Severity.ERROR)
    return ("Prisma query", Severity.ERROR) if _prisma_parts(callee) is not None else _classify_member_call(callee)


def _loop_findings(parsed: ParsedFile, loop: Node) -> Iterator[Finding]:
    body = loop.child_by_field_name("body")
    if body is None or not (targets := _loop_vars(parsed, loop)):
        return
    for node in owned_nodes(body, SCRIPT_STOP):
        call = node.named_child(0) if node.type == "await_expression" and node.named_child_count else None
        if call is None or call.type != "call_expression":
            continue
        if (classified := _classify_awaited_call(call)) is None or not _refs_loop_var(parsed, call, targets):
            continue
        kind, severity = classified
        msg = f"{kind} runs inside a loop over loop item (N+1); batch or parallelize the read"
        yield Finding(parsed.path, line_of(call), CHECK_ID, severity, msg)


def _is_route_file(parsed: ParsedFile) -> bool:
    parts = {part.lower() for part in parsed.pure_path.parts[:-1]}
    stem = parsed.pure_path.stem.lower()
    return bool(parts & ROUTE_PATH_PARTS) or stem in ROUTE_PATH_PARTS or stem.endswith((".route", ".controller"))


def _is_route_ancestor(parsed: ParsedFile, node: Node) -> bool:
    if node.type == "function_declaration":
        name = parsed.text_of(node.child_by_field_name("name")) or ""
        return name in HTTP_HANDLER_NAMES and node.parent is not None and node.parent.type == "export_statement"
    if node.type == "call_expression":
        _, dot, method = callee_of(node).rpartition(".")
        return bool(dot) and method in ROUTER_METHODS
    return False


def _inside_route_handler(parsed: ParsedFile, node: Node) -> bool:
    parent = node.parent
    while parent is not None:
        if _is_route_ancestor(parsed, parent):
            return True
        parent = parent.parent
    return False


def _has_take_or_spread(parsed: ParsedFile, arg: Node) -> bool:
    if arg.type != "object":
        return True
    for child in arg.named_children:
        if child.type == "spread_element":
            return True
        if child.type == "pair" and parsed.text_of(child.child_by_field_name("key")) == "take":
            return True
        if child.type == "shorthand_property_identifier" and parsed.text_of(child) == "take":
            return True
    return False


def _unbounded_find_many_findings(parsed: ParsedFile) -> Iterator[Finding]:
    if "findMany" not in parsed.text:
        return
    in_route_file = _is_route_file(parsed)
    for call in parsed.nodes_of("call_expression"):
        if (parts := _prisma_parts(callee_of(call))) is None or parts[1] != "findMany":
            continue
        if not in_route_file and not _inside_route_handler(parsed, call):
            continue
        args = call.child_by_field_name("arguments")
        first = args.named_child(0) if args is not None and args.named_child_count else None
        if first is None or not _has_take_or_spread(parsed, first):
            msg = "unbounded prisma.findMany() without 'take' limit in route handler; add a 'take' cap or pagination"
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, msg)


def script_loop_findings(parsed: ParsedFile) -> list[Finding]:
    if parsed.is_test:
        return []
    findings = [f for loop in parsed.nodes_of(*LOOP_KINDS) for f in _loop_findings(parsed, loop)]
    findings.extend(_unbounded_find_many_findings(parsed))
    return sorted(findings, key=lambda item: item.line) if len(findings) > 1 else findings
