from collections.abc import Iterator
from operator import itemgetter

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax import parsing as sp
from pristine.syntax.nodes import FUNCTION_KINDS

CHECK_ID = "SAFE-34"
CREATE_CONTEXT_CALLEES = frozenset({"createContext", "React.createContext"})
USE_STATE_CALLEES = frozenset({"useState", "React.useState"})
INSERTION_CALLEES = frozenset({"useInsertionEffect", "React.useInsertionEffect"})
UNSTABLE_KINDS = frozenset({"object", "array", "arrow_function", "function_expression", "new_expression"})
NEW_TOKENS = ("QueryClient", "WebSocket", "EventSource", "Worker", "BroadcastChannel", "Intl")
NEW_ALLOCATIONS = frozenset(NEW_TOKENS[:-1]) | {
    f"Intl.{n}" for n in ("NumberFormat", "DateTimeFormat", "Collator", "RelativeTimeFormat")
}
CALL_ALLOCATIONS = (
    CREATE_CONTEXT_CALLEES
    | {"createBrowserRouter", "createHashRouter", "axios.create"}
    | {"z.object", "z.union", "z.discriminatedUnion"}
)
SIDE_EFFECT_CALLS = (
    jn.FETCH_CALLEES
    | {"setTimeout", "window.setTimeout", "queueMicrotask", "window.scrollTo"}
    | {f"{s}.{m}" for s in ("localStorage", "sessionStorage") for m in ("setItem", "removeItem", "clear")}
)
MUTATE_SUFFIXES = (".mutate", ".mutateAsync")
CALL_ALLOC_TOKENS = ("Router", "createContext", "axios", "z.", "useInsertionEffect")
SIDE_EFFECT_TOKENS = ("fetch", "mutate", "Storage", "setTimeout", "queueMicrotask", "scrollTo")
PROVIDER_FIX = "memoize the Context Provider value with useMemo/useCallback or lift static values to module scope"
ALLOC_FIX = "move this allocation to module scope, a lazy useState initializer, or useMemo"
EFFECT_FIX = "move render-body side effects into event handlers or a dedicated data/store primitive"
SETTER_FIX = "do not call a useState setter unconditionally during render; derive state or guard the update"
INSERTION_FIX = "avoid useInsertionEffect in application code; reserve it for CSS-in-JS libraries"

type _Roles = dict[int, tuple[bool, bool]]


def _err(path: str, node: Node, message: str) -> Finding:
    return Finding(path, sp.line_of(node), CHECK_ID, Severity.ERROR, message)


def _fn_role(parsed: sp.ParsedFile, fn: Node, cache: _Roles) -> tuple[bool, bool]:
    if (role := cache.get(fn.id)) is None:
        body = fn.child_by_field_name("body") if fn.type in jn.SCRIPT_FN_KINDS else None
        ok = body is not None and body.type not in FUNCTION_KINDS
        role = cache[fn.id] = jn.scope_role(parsed, fn, require_jsx_for_named=True)[1:] if ok else (False, False)
    return role


def _second_array_slot(pat: Node) -> Node | None:
    slot = 0
    for child in pat.children:
        slot += child.type == ","
        if child.is_named and child.type != "comment" and slot == 1:
            return child
    return None


def _unstable_locals(parsed: sp.ParsedFile, fn: Node) -> set[str]:
    if (body := fn.child_by_field_name("body")) is None:
        return set()
    stmts = body.named_children if body.type == "statement_block" else ()
    names = {parsed.text_of(s.child_by_field_name("name")) or "" for s in stmts if s.type == "function_declaration"}
    lo, hi = body.start_byte, body.end_byte
    for d in parsed.nodes_of("variable_declarator"):
        if d.start_byte < lo or d.end_byte > hi:
            continue
        t = d.child_by_field_name("name")
        v = jn.unwrap_parens(d.child_by_field_name("value")) if t is not None and t.type == "identifier" else None
        if t is not None and v is not None and v.type in UNSTABLE_KINDS and jn.enclosing_body_function(d) == fn:
            names.add(parsed.text_of(t) or "")
    names.discard("")
    return names


def _owning_render_fn(parsed: sp.ParsedFile, element: Node, roles: _Roles) -> Node | None:
    holder = element.parent
    while holder is not None and not (holder.type in jn.SCRIPT_FN_KINDS and any(_fn_role(parsed, holder, roles))):
        holder = holder.parent
    return holder


def _is_unstable_expr(parsed: sp.ParsedFile, expr: Node, owner: Node, cache: dict[int, set[str]]) -> bool:
    if expr.type != "identifier":
        return expr.type in UNSTABLE_KINDS
    if owner.id not in cache:
        cache[owner.id] = _unstable_locals(parsed, owner)
    return (parsed.text_of(expr) or "") in cache[owner.id]


def _provider_findings(parsed: sp.ParsedFile, roles: _Roles) -> Iterator[Finding]:
    has_ctx = "createContext" in parsed.text
    ctx = jn.assigned_call_names(parsed, CREATE_CONTEXT_CALLEES, unwrap=True) if has_ctx else set()
    cache: dict[int, set[str]] = {}
    for elem in jn.jsx_openings(parsed):
        tag = jn.tag_name(elem, parsed)
        if not (tag.endswith(".Provider") or tag in ctx):
            continue
        attr = jn.jsx_attr(elem, "value", parsed)
        if attr is None or attr.type != "jsx_expression" or attr.named_child_count != 1:
            continue
        expr = jn.unwrap_parens(attr.named_child(0))
        owner = None if expr is None else _owning_render_fn(parsed, elem, roles)
        if expr is not None and owner is not None and _is_unstable_expr(parsed, expr, owner, cache):
            yield _err(parsed.path, elem, f"unstable value passed to '{tag}'; {PROVIDER_FIX}")


def _unconditional_setters(parsed: sp.ParsedFile, fn: Node, setters: set[str]) -> list[Finding]:
    body = fn.child_by_field_name("body")
    found: list[Finding] = []
    for s in body.named_children if body is not None and body.type == "statement_block" else ():
        is_expr = s.type == "expression_statement" and s.named_child_count == 1
        expr = jn.unwrap_parens(s.named_child(0)) if is_expr else None
        if expr is not None and expr.type == "call_expression" and (c := jn.callee_text(parsed, expr)) in setters:
            found.append(_err(parsed.path, expr, f"unconditional '{c}()' call in render body; {SETTER_FIX}"))
    return found


def _collect_setters(parsed: sp.ParsedFile, roles: _Roles, fns: dict[int, Node]) -> dict[int, list[Finding]]:
    by_fn: dict[int, set[str]] = {}
    for d in parsed.nodes_of("variable_declarator"):
        p = d.child_by_field_name("name")
        v = jn.unwrap_parens(d.child_by_field_name("value")) if p is not None and p.type == "array_pattern" else None
        if p is None or v is None or v.type != "call_expression" or jn.callee_text(parsed, v) not in USE_STATE_CALLEES:
            continue
        slot = _second_array_slot(p)
        sname = parsed.text_of(slot) or "" if slot is not None and slot.type == "identifier" else ""
        if sname and (fn := jn.enclosing_body_function(d)) is not None and _fn_role(parsed, fn, roles)[0]:
            by_fn.setdefault(fn.id, set()).add(sname)
            fns[fn.id] = fn
    return {fid: found for fid, s in by_fn.items() if (found := _unconditional_setters(parsed, fns[fid], s))}


def _call_message(callee: str, *, alloc: bool, fx: bool) -> tuple[str, bool] | None:
    if alloc and callee in CALL_ALLOCATIONS:
        return f"calls '{callee}()' during render; {ALLOC_FIX}", False
    if alloc and callee in INSERTION_CALLEES:
        return f"calls '{callee}'; {INSERTION_FIX}", False
    if fx and (callee in SIDE_EFFECT_CALLS or callee.endswith(MUTATE_SUFFIXES)):
        return f"runs side effect '{callee}()' during render; {EFFECT_FIX}", True
    return None


def _body_hits(parsed: sp.ParsedFile, *, has_jsx: bool) -> Iterator[tuple[Node, str, bool]]:
    text = parsed.text
    for n in parsed.nodes_of("new_expression") if "new" in text and any(t in text for t in NEW_TOKENS) else ():
        if (ctor := jn.compact_of(parsed, n.child_by_field_name("constructor"))) in NEW_ALLOCATIONS:
            yield n, f"allocates 'new {ctor}()' during render; {ALLOC_FIX}", False
    alloc, fx = any(t in text for t in CALL_ALLOC_TOKENS), has_jsx and any(t in text for t in SIDE_EFFECT_TOKENS)
    for n in parsed.nodes_of("call_expression") if alloc or fx else ():
        if (hit := _call_message(jn.callee_text(parsed, n), alloc=alloc, fx=fx)) is not None:
            yield n, hit[0], hit[1]
    has_doc = has_jsx and "document" in text and "title" in text
    for n in parsed.nodes_of("assignment_expression", "augmented_assignment_expression") if has_doc else ():
        if jn.compact_of(parsed, n.child_by_field_name("left")) == "document.title":
            yield n, f"mutates 'document.title' during render; {EFFECT_FIX}", True


def check_render_safety(parsed: sp.ParsedFile) -> list[Finding]:
    if not jn.is_eligible(parsed, jn.SCRIPT_LANGUAGES_SET, skip_tests=True):
        return []
    text = parsed.text
    has_jsx = "<" in text and jn.has_jsx(parsed)
    if not has_jsx and not jn.has_hook_token(parsed):
        return []
    roles, fns, body_by_fn = dict[int, tuple[bool, bool]](), dict[int, Node](), dict[int, list[tuple[int, Finding]]]()
    for node, msg, comp_only in _body_hits(parsed, has_jsx=has_jsx):
        if (fn := jn.enclosing_body_function(node)) is None:
            continue
        is_comp, is_hook = _fn_role(parsed, fn, roles)
        if is_comp or (is_hook and not comp_only):
            fns[fn.id] = fn
            body_by_fn.setdefault(fn.id, []).append((node.start_byte, _err(parsed.path, node, msg)))
    setters_by_fn = _collect_setters(parsed, roles, fns) if has_jsx and "useState" in text else {}
    findings: list[Finding] = []
    for fid in sorted(fns, key=lambda i: (fns[i].start_byte, -fns[i].end_byte)):
        findings.extend(map(itemgetter(1), sorted(body_by_fn.get(fid, ()), key=itemgetter(0))))
        findings.extend(setters_by_fn.get(fid, ()))
    if has_jsx and ("Provider" in text or "createContext" in text):
        findings.extend(_provider_findings(parsed, roles))
    return findings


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
    run=check_render_safety,
)
