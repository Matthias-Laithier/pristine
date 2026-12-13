from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.reports.findings import Finding, Severity
from pristine.syntax import parsing as sp

APP_ROUTE_FILES = frozenset({f"{base}.{ext}" for base in ("page", "layout") for ext in ("tsx", "jsx", "ts", "js")})
SERVER_ONLY_MODULES = frozenset(
    {
        "fs",
        "fs/promises",
        "path",
        "child_process",
        "crypto",
        "server-only",
        "@prisma/client",
        "drizzle-orm",
        "pg",
        "ioredis",
        "better-sqlite3",
        "next/headers",
    }
)
SERVER_ACTION_CALLS = (
    frozenset({"revalidatePath", "revalidateTag", "db.insert", "db.update", "db.delete"}) | jn.FETCH_CALLEES
)
PARSE_METHODS = frozenset({"parse", "safeParse", "parseAsync", "safeParseAsync"})
NON_SCHEMA_PARSE_RECEIVERS = frozenset(
    {"JSON", "Date", "URL", "path", "querystring", "qs", "cookie", "toml", "yaml", "YAML", "ini", "Number"}
)
CLIENT_ROUTE_MSG = (
    "avoid marking Next.js App Router page/layout files as 'use client'; "
    "keep routes as Server Components and push 'use client' down to interactive leaf components"
)
SERVER_ACTION_MSG = (
    "Server Actions are public HTTP endpoints; "
    "validate inputs at runtime with a schema (e.g. Zod safeParse) before mutating state"
)


def _directive_node(parsed: sp.ParsedFile, container: Node, target: str) -> Node | None:
    for child in container.named_children:
        if child.type == "comment":
            continue
        if child.type != "expression_statement":
            return None
        inner = child.named_child(0) if child.named_child_count == 1 else None
        if inner is None or inner.type != "string":
            return None
        if (parsed.text_of(inner) or "").strip("\"'") == target:
            return child
    return None


def _is_server_only_module(mod: str) -> bool:
    return (
        mod.startswith("node:")
        or mod in SERVER_ONLY_MODULES
        or any(mod.startswith(f"{pkg}/") for pkg in SERVER_ONLY_MODULES)
    )


def _server_import_finding(parsed: sp.ParsedFile, imp: Node, check_id: str) -> Finding | None:
    if any(child.type == "type" for child in imp.children):
        return None
    mod = (parsed.text_of(imp.child_by_field_name("source")) or "").strip("\"'")
    if not mod or not _is_server_only_module(mod):
        return None
    msg = (
        f"client component imports server-only module '{mod}'; move server code to a Server Component or Server Action"
    )
    return Finding(parsed.path, sp.line_of(imp), check_id, Severity.ERROR, msg)


def _client_boundary_findings(parsed: sp.ParsedFile, client_dir: Node, check_id: str) -> Iterator[Finding]:
    parts = parsed.pure_path.parts
    if "app" in parts[:-1] and parsed.pure_path.name in APP_ROUTE_FILES:
        yield Finding(parsed.path, sp.line_of(client_dir), check_id, Severity.WARNING, CLIENT_ROUTE_MSG)
    for imp in parsed.nodes_of("import_statement"):
        if (finding := _server_import_finding(parsed, imp, check_id)) is not None:
            yield finding


def _is_async_fn(fn: Node) -> bool:
    return bool(fn.children) and fn.children[0].type == "async"


def _has_params(fn: Node) -> bool:
    if fn.child_by_field_name("parameter") is not None:
        return True
    params = fn.child_by_field_name("parameters")
    return params is not None and any(child.type != "comment" for child in params.named_children)


def _is_mutation_callee(callee: str) -> bool:
    return callee in SERVER_ACTION_CALLS or callee.startswith("prisma.") or ".prisma." in callee


def _lexical_async_fns(decl: Node) -> Iterator[Node]:
    for var in decl.named_children:
        if var.type != "variable_declarator":
            continue
        val = jn.unwrap_parens(var.child_by_field_name("value"))
        if val is not None and val.type in {"arrow_function", "function_expression"} and _is_async_fn(val):
            yield val


def _exported_async_actions(parsed: sp.ParsedFile) -> Iterator[Node]:
    for raw in parsed.root.named_children:
        if raw.type != "export_statement" or (decl := raw.child_by_field_name("declaration")) is None:
            continue
        if decl.type == "function_declaration" and _is_async_fn(decl):
            yield decl
        elif decl.type == "lexical_declaration":
            yield from _lexical_async_fns(decl)


def _inline_server_actions(parsed: sp.ParsedFile) -> Iterator[Node]:
    for fn in parsed.nodes_of(*jn.SCRIPT_FN_KINDS):
        if not _is_async_fn(fn):
            continue
        body = fn.child_by_field_name("body")
        if (
            body is not None
            and body.type == "statement_block"
            and _directive_node(parsed, body, "use server") is not None
        ):
            yield fn


def _is_schema_parse_call(callee: str) -> bool:
    receiver, dot, method = callee.rpartition(".")
    if method not in PARSE_METHODS:
        return False
    if method == "parse":
        tail = receiver.rsplit(".", 1)[-1]
        return bool(dot) and tail not in NON_SCHEMA_PARSE_RECEIVERS
    return True


def _action_needs_validation(parsed: sp.ParsedFile, fn: Node) -> bool:
    if not _has_params(fn) or (body := fn.child_by_field_name("body")) is None:
        return False
    has_mut = False
    for call in sp.typed_nodes(body, "call_expression"):
        callee = jn.callee_text(parsed, call)
        if _is_schema_parse_call(callee):
            return False
        if _is_mutation_callee(callee):
            has_mut = True
    return has_mut


def _server_action_findings(parsed: sp.ParsedFile, *, file_level: bool, check_id: str) -> Iterator[Finding]:
    seen: set[int] = set()
    candidates = list(_exported_async_actions(parsed)) if file_level else []
    candidates.extend(_inline_server_actions(parsed))
    for fn in candidates:
        if fn.id in seen:
            continue
        seen.add(fn.id)
        if _action_needs_validation(parsed, fn):
            yield Finding(parsed.path, sp.line_of(fn), check_id, Severity.WARNING, SERVER_ACTION_MSG)


def nextjs_findings(parsed: sp.ParsedFile, check_id: str) -> Iterator[Finding]:
    text = parsed.text
    if "use client" in text and (client_dir := _directive_node(parsed, parsed.root, "use client")) is not None:
        yield from _client_boundary_findings(parsed, client_dir, check_id)
    if "use server" in text:
        file_level = _directive_node(parsed, parsed.root, "use server") is not None
        yield from _server_action_findings(parsed, file_level=file_level, check_id=check_id)
