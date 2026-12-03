from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend.jsx_nodes import JSX_OPENING_KINDS, jsx_attributes, tag_name
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, line_of, node_text, owned_nodes, returns_jsx, script_function_name

CHECK_ID = "SAFE-34"
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
HOOK_PREFIX_LEN = 3
STATE_TUPLE_MIN = 2
CREATE_CONTEXT_CALLEES = frozenset({"createContext", "React.createContext"})
USE_STATE_CALLEES = frozenset({"useState", "React.useState"})
INSERTION_CALLEES = frozenset({"useInsertionEffect", "React.useInsertionEffect"})
UNSTABLE_KINDS = frozenset({"object", "array", "arrow_function", "function_expression", "new_expression"})
NEW_ALLOCATIONS = frozenset({"QueryClient", "WebSocket", "EventSource", "Worker", "BroadcastChannel"}) | {
    f"Intl.{n}" for n in ("NumberFormat", "DateTimeFormat", "Collator", "RelativeTimeFormat")
}
CALL_ALLOCATIONS = frozenset(
    {"createBrowserRouter", "createHashRouter", "createContext", "React.createContext", "axios.create"}
) | {f"z.{n}" for n in ("object", "union", "discriminatedUnion")}
SIDE_EFFECT_CALLS = (
    frozenset({"fetch", "window.fetch", "globalThis.fetch", "setTimeout", "window.setTimeout"})
    | {"queueMicrotask", "window.scrollTo"}
    | {f"{s}.{m}" for s in ("localStorage", "sessionStorage") for m in ("setItem", "removeItem", "clear")}
)
MUTATE_SUFFIXES = (".mutate", ".mutateAsync")
REQUIRED_TOKENS = (
    ("Provider", "createContext", "QueryClient", "Router", "Intl", "axios", "WebSocket", "EventSource")
    + ("Worker", "BroadcastChannel", "fetch", "mutate", "Storage", "setTimeout", "queueMicrotask", "scrollTo")
    + ("title", "useState", "useInsertionEffect", "object", "union", "discriminatedUnion")
)
REQUIRED_TEXT = dict.fromkeys(SCRIPT_LANGUAGES, REQUIRED_TOKENS)
PROVIDER_FIX = "memoize the Context Provider value with useMemo/useCallback or lift static values to module scope"
ALLOC_FIX = "move this allocation to module scope, a lazy useState initializer, or useMemo"
EFFECT_FIX = "move render-body side effects into event handlers or a dedicated data/store primitive"
SETTER_FIX = "do not call a useState setter unconditionally during render; derive state or guard the update"
INSERTION_FIX = "avoid useInsertionEffect in application code; reserve it for CSS-in-JS libraries"


def _err(path: str, node: Node, message: str) -> Finding:
    return Finding(path, line_of(node), CHECK_ID, Severity.ERROR, message)


def _unwrap(node: Node | None) -> Node | None:
    while node is not None and node.type == "parenthesized_expression" and node.named_children:
        node = node.named_children[0]
    return node


def _scope_role(node: Node) -> tuple[bool, bool]:
    name = script_function_name(node)
    if name is not None and name:
        is_comp = name[0].isupper() and any(ch.islower() for ch in name)
        is_hook = len(name) > HOOK_PREFIX_LEN and name.startswith("use") and name[HOOK_PREFIX_LEN].isupper()
        return is_comp, is_hook
    return node.parent is not None and node.parent.type == "export_statement" and returns_jsx(node), False


def _context_names(parsed: ParsedFile) -> set[str]:
    names: set[str] = set()
    for decl in parsed.nodes_of("variable_declarator"):
        target, val = decl.child_by_field_name("name"), _unwrap(decl.child_by_field_name("value"))
        if target is None or target.type != "identifier" or val is None or val.type != "call_expression":
            continue
        if callee_of(val) in CREATE_CONTEXT_CALLEES:
            names.add(node_text(target) or "")
    return names


def _unstable_locals(body: Node, nodes: list[Node]) -> set[str]:
    unstable: set[str] = set()
    for node in nodes:
        if node.type != "variable_declarator":
            continue
        target, val = node.child_by_field_name("name"), _unwrap(node.child_by_field_name("value"))
        if target is not None and target.type == "identifier" and val is not None and val.type in UNSTABLE_KINDS:
            unstable.add(node_text(target) or "")
    for stmt in body.named_children if body.type == "statement_block" else ():
        if stmt.type == "function_declaration" and (fn_name := node_text(stmt.child_by_field_name("name"))) is not None:
            unstable.add(fn_name)
    return unstable


def _state_setters(nodes: list[Node]) -> set[str]:
    setters: set[str] = set()
    for node in nodes:
        if node.type != "variable_declarator":
            continue
        pat, val = node.child_by_field_name("name"), _unwrap(node.child_by_field_name("value"))
        if pat is None or pat.type != "array_pattern" or len(pat.named_children) < STATE_TUPLE_MIN:
            continue
        if val is None or val.type != "call_expression" or callee_of(val) not in USE_STATE_CALLEES:
            continue
        if pat.named_children[1].type == "identifier":
            setters.add(node_text(pat.named_children[1]) or "")
    return setters


def _node_finding(path: str, node: Node, *, is_comp: bool) -> Finding | None:
    if node.type == "new_expression":
        ctor = "".join((node_text(node.child_by_field_name("constructor")) or "").split())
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
    if is_assign and "".join((node_text(node.child_by_field_name("left")) or "").split()) == "document.title":
        return _err(path, node, f"mutates 'document.title' during render; {EFFECT_FIX}")
    return None


def _unconditional_setter_findings(path: str, body: Node, setters: set[str]) -> Iterator[Finding]:
    if body.type != "statement_block" or not setters:
        return
    for stmt in body.named_children:
        if stmt.type != "expression_statement" or len(stmt.named_children) != 1:
            continue
        expr = _unwrap(stmt.named_children[0])
        if expr is not None and expr.type == "call_expression" and (callee := callee_of(expr)) in setters:
            yield _err(path, expr, f"unconditional '{callee}()' call in render body; {SETTER_FIX}")


def _is_unstable_local(element: Node, name: str, unstable_by_fn: dict[int, set[str]]) -> bool:
    holder = element.parent
    while holder is not None:
        if holder.id in unstable_by_fn:
            return name in unstable_by_fn[holder.id]
        holder = holder.parent
    return False


def _provider_findings(
    parsed: ParsedFile, ctx_names: set[str], unstable_by_fn: dict[int, set[str]]
) -> Iterator[Finding]:
    for elem in parsed.nodes_of(*JSX_OPENING_KINDS):
        tag, attr = tag_name(elem), jsx_attributes(elem).get("value")
        if not (tag.endswith(".Provider") or tag in ctx_names):
            continue
        if attr is None or attr.type != "jsx_expression" or len(attr.named_children) != 1:
            continue
        if (expr := _unwrap(attr.named_children[0])) is None:
            continue
        bad_local = expr.type == "identifier" and _is_unstable_local(elem, node_text(expr) or "", unstable_by_fn)
        if expr.type in UNSTABLE_KINDS or bad_local:
            yield _err(parsed.path, elem, f"unstable value passed to '{tag}'; {PROVIDER_FIX}")


def _function_findings(path: str, fn: Node, unstable_by_fn: dict[int, set[str]]) -> list[Finding]:
    is_comp, is_hk = _scope_role(fn)
    body = fn.child_by_field_name("body")
    if body is None or body.type in FUNCTION_KINDS or not (is_comp or is_hk):
        return []
    nodes = [body, *owned_nodes(body, FUNCTION_KINDS)]
    found = [f for node in nodes if (f := _node_finding(path, node, is_comp=is_comp)) is not None]
    if is_comp:
        unstable_by_fn[fn.id] = _unstable_locals(body, nodes)
        found.extend(_unconditional_setter_findings(path, body, _state_setters(nodes)))
    return found


def check_render_safety(parsed: ParsedFile) -> list[Finding]:
    if parsed.language not in SCRIPT_LANGUAGES or parsed.path.endswith(DECLARATION_SUFFIXES):
        return []
    if is_test_path(PurePath(parsed.path)):
        return []
    findings: list[Finding] = []
    unstable_by_fn: dict[int, set[str]] = {}
    for fn in parsed.nodes_of("function_declaration", "arrow_function", "function_expression"):
        findings.extend(_function_findings(parsed.path, fn, unstable_by_fn))
    findings.extend(_provider_findings(parsed, _context_names(parsed), unstable_by_fn))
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
    run=requiring(mentions_any(REQUIRED_TEXT), check_render_safety),
)
