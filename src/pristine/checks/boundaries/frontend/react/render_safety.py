from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax import parsing as sp
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import FUNCTION_KINDS

CHECK_ID = "SAFE-34"
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
HOOK_PREFIX_LEN = 3
CREATE_CONTEXT_CALLEES = frozenset({"createContext", "React.createContext"})
USE_STATE_CALLEES = frozenset({"useState", "React.useState"})
INSERTION_CALLEES = frozenset({"useInsertionEffect", "React.useInsertionEffect"})
UNSTABLE_KINDS = frozenset({"object", "array", "arrow_function", "function_expression", "new_expression"})
NEW_ALLOCATIONS = frozenset(
    {"QueryClient", "WebSocket", "EventSource", "Worker", "BroadcastChannel"}
    | {f"Intl.{n}" for n in ("NumberFormat", "DateTimeFormat", "Collator", "RelativeTimeFormat")}
)
CALL_ALLOCATIONS = frozenset(
    {"createBrowserRouter", "createHashRouter", "createContext", "React.createContext", "axios.create"}
    | {f"z.{n}" for n in ("object", "union", "discriminatedUnion")}
)
SIDE_EFFECT_CALLS = frozenset(
    {
        "fetch",
        "window.fetch",
        "globalThis.fetch",
        "setTimeout",
        "window.setTimeout",
        "queueMicrotask",
        "window.scrollTo",
    }
    | {f"{s}.{m}" for s in ("localStorage", "sessionStorage") for m in ("setItem", "removeItem", "clear")}
)
MUTATE_SUFFIXES = (".mutate", ".mutateAsync")
REQUIRED_TEXT = dict.fromkeys(
    SCRIPT_LANGUAGES,
    ("Provider", "createContext", "QueryClient", "Router", "Intl", "axios", "WebSocket", "EventSource")
    + ("Worker", "BroadcastChannel", "fetch", "mutate", "Storage", "setTimeout", "queueMicrotask", "scrollTo")
    + ("document", "useState", "useInsertionEffect", "z."),
)
PROVIDER_FIX = "memoize the Context Provider value with useMemo/useCallback or lift static values to module scope"
ALLOC_FIX = "move this allocation to module scope, a lazy useState initializer, or useMemo"
EFFECT_FIX = "move render-body side effects into event handlers or a dedicated data/store primitive"
SETTER_FIX = "do not call a useState setter unconditionally during render; derive state or guard the update"
INSERTION_FIX = "avoid useInsertionEffect in application code; reserve it for CSS-in-JS libraries"


def _err(path: str, node: Node, message: str) -> Finding:
    return Finding(path, sp.line_of(node), CHECK_ID, Severity.ERROR, message)


def _unwrap(node: Node | None) -> Node | None:
    while node is not None and node.type == "parenthesized_expression" and node.named_children:
        node = node.named_children[0]
    return node


def _scope_role(node: Node) -> tuple[bool, bool]:
    if name := sp.script_function_name(node) or "":
        is_comp = name[0].isupper() and any(ch.islower() for ch in name) and sp.returns_jsx(node)
        return is_comp, len(name) > HOOK_PREFIX_LEN and name.startswith("use") and name[HOOK_PREFIX_LEN].isupper()
    holder = jn.unwrap_hoc_holder(node)
    return holder is not None and holder.type == "export_statement" and sp.returns_jsx(node), False


def _context_names(parsed: sp.ParsedFile) -> set[str]:
    names: set[str] = set()
    for d in parsed.nodes_of("variable_declarator"):
        t, v = d.child_by_field_name("name"), _unwrap(d.child_by_field_name("value"))
        if t is None or v is None or t.type != "identifier" or v.type != "call_expression":
            continue
        if callee_of(v) in CREATE_CONTEXT_CALLEES:
            names.add(sp.node_text(t) or "")
    return names


def _unstable_locals(body: Node, nodes: list[Node]) -> set[str]:
    unstable: set[str] = set()
    for n in nodes:
        t = n.child_by_field_name("name") if n.type == "variable_declarator" else None
        v = _unwrap(n.child_by_field_name("value")) if t is not None and t.type == "identifier" else None
        if t is not None and v is not None and v.type in UNSTABLE_KINDS:
            unstable.add(sp.node_text(t) or "")
    stmts = body.named_children if body.type == "statement_block" else ()
    fn_names = (sp.node_text(s.child_by_field_name("name")) for s in stmts if s.type == "function_declaration")
    return unstable | {n for n in fn_names if n is not None}


def _second_array_slot(pat: Node) -> Node | None:
    slot = 0
    for child in pat.children:
        if child.type == ",":
            slot += 1
        elif child.is_named and child.type != "comment" and slot == 1:
            return child
    return None


def _state_setters(nodes: list[Node]) -> set[str]:
    setters: set[str] = set()
    for n in nodes:
        p = n.child_by_field_name("name") if n.type == "variable_declarator" else None
        v = _unwrap(n.child_by_field_name("value")) if p is not None and p.type == "array_pattern" else None
        is_state = p is not None and v is not None and v.type == "call_expression" and callee_of(v) in USE_STATE_CALLEES
        if is_state and (s := _second_array_slot(p)) is not None and s.type == "identifier":
            setters.add(sp.node_text(s) or "")
    return setters


def _node_finding(path: str, node: Node, *, is_comp: bool) -> Finding | None:
    if node.type == "new_expression":
        ctor = "".join((sp.node_text(node.child_by_field_name("constructor")) or "").split())
        if ctor in NEW_ALLOCATIONS:
            return _err(path, node, f"allocates 'new {ctor}()' during render; {ALLOC_FIX}")
    if node.type == "call_expression":
        callee = callee_of(node)
        if callee in CALL_ALLOCATIONS:
            return _err(path, node, f"calls '{callee}()' during render; {ALLOC_FIX}")
        if callee in INSERTION_CALLEES:
            return _err(path, node, f"calls '{callee}'; {INSERTION_FIX}")
        if is_comp and (callee in SIDE_EFFECT_CALLS or callee.endswith(MUTATE_SUFFIXES)):
            return _err(path, node, f"runs side effect '{callee}()' during render; {EFFECT_FIX}")
    is_assign = is_comp and node.type in {"assignment_expression", "augmented_assignment_expression"}
    if is_assign and "".join((sp.node_text(node.child_by_field_name("left")) or "").split()) == "document.title":
        return _err(path, node, f"mutates 'document.title' during render; {EFFECT_FIX}")
    return None


def _unconditional_setter_findings(path: str, body: Node, setters: set[str]) -> Iterator[Finding]:
    for stmt in body.named_children if body.type == "statement_block" and setters else ():
        is_expr = stmt.type == "expression_statement" and len(stmt.named_children) == 1
        expr = _unwrap(stmt.named_children[0]) if is_expr else None
        if expr is not None and expr.type == "call_expression" and (callee := callee_of(expr)) in setters:
            yield _err(path, expr, f"unconditional '{callee}()' call in render body; {SETTER_FIX}")


def _owning_unstable_locals(element: Node, unstable_by_fn: dict[int, set[str]]) -> set[str] | None:
    holder = element.parent
    while holder is not None:
        if holder.id in unstable_by_fn:
            return unstable_by_fn[holder.id]
        holder = holder.parent
    return None


def _provider_findings(parsed: sp.ParsedFile, ctx: set[str], unstable_by_fn: dict[int, set[str]]) -> Iterator[Finding]:
    for elem in parsed.nodes_of(*jn.JSX_OPENING_KINDS):
        tag, attr = jn.tag_name(elem), jn.jsx_attributes(elem).get("value")
        if not (tag.endswith(".Provider") or tag in ctx) or attr is None or attr.type != "jsx_expression":
            continue
        expr = _unwrap(attr.named_children[0]) if len(attr.named_children) == 1 else None
        if expr is None or (unstable := _owning_unstable_locals(elem, unstable_by_fn)) is None:
            continue
        if expr.type in UNSTABLE_KINDS or (expr.type == "identifier" and (sp.node_text(expr) or "") in unstable):
            yield _err(parsed.path, elem, f"unstable value passed to '{tag}'; {PROVIDER_FIX}")


def _function_findings(path: str, fn: Node, unstable_by_fn: dict[int, set[str]]) -> list[Finding]:
    is_comp, is_hk = _scope_role(fn)
    body = fn.child_by_field_name("body")
    if body is None or body.type in FUNCTION_KINDS or not (is_comp or is_hk):
        return []
    nodes = [body, *sp.owned_nodes(body, FUNCTION_KINDS)]
    unstable_by_fn[fn.id] = _unstable_locals(body, nodes)
    found = [f for node in nodes if (f := _node_finding(path, node, is_comp=is_comp)) is not None]
    return [*found, *_unconditional_setter_findings(path, body, _state_setters(nodes))] if is_comp else found


def check_render_safety(parsed: sp.ParsedFile) -> list[Finding]:
    exempt = parsed.language not in SCRIPT_LANGUAGES or parsed.path.endswith(DECLARATION_SUFFIXES)
    if exempt or is_test_path(PurePath(parsed.path)):
        return []
    unstable_by_fn: dict[int, set[str]] = {}
    fns = parsed.nodes_of("function_declaration", "arrow_function", "function_expression")
    found = [f for fn in fns for f in _function_findings(parsed.path, fn, unstable_by_fn)]
    return [*found, *_provider_findings(parsed, _context_names(parsed), unstable_by_fn)]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="React Render Purity, Context Stability, and Allocations",
    summary=(
        "Unstable Context Provider values (inline or unmemoized local objects/arrays/functions/new expressions), "
        "stateful or expensive allocations in component/hook render bodies (QueryClient, routers, createContext, Zod "
        "schemas, Intl formatters, axios.create, WebSocket/EventSource/Worker/BroadcastChannel), direct render-body "
        "side effects (fetch, mutate, web storage writes, timers, scrollTo, document.title), unconditional render "
        "useState setters, and useInsertionEffect in JS/TS/JSX/TSX. Tests and .d.ts are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_render_safety),
)
