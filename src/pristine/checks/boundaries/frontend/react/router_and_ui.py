from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.checks.core.placement.service_location import is_in_service_dir
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax import parsing as sp
from pristine.syntax.calls import callee_of

CHECK_ID = "SAFE-36"
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
HOOK_PREFIX_LEN = 3
MIN_MEGA_ROUTER_ROUTES = 6
FETCH_CALLEES = frozenset({"fetch", "window.fetch", "globalThis.fetch"})
NETWORK_CTORS = frozenset(
    {f"{p}{c}" for p in ("", "window.", "globalThis.") for c in ("WebSocket", "EventSource", "XMLHttpRequest")}
)
REACT_ROUTER_MODULES = frozenset({"react-router", "react-router-dom"})
ROUTER_FACTORIES = frozenset({"createBrowserRouter", "createHashRouter"})
LAZY_CALLEES = frozenset({"lazy", "React.lazy"})
STATIC_FILE_SUFFIXES = (".pdf", ".csv", ".zip", ".png", ".svg", ".json")
REQUIRED_TEXT = dict.fromkeys(SCRIPT_LANGUAGES, ("fetch", "WebSocket", "EventSource", "XMLHttpRequest", "react-router"))
NETWORK_FIX = "move network calls to services/ or api/"
LINK_FIX = 'use React Router <Link to="..."> instead of an internal <a href="..."> to avoid full page reloads'
SPLIT_FIX = "code-split large route tables with lazy route modules or React.lazy"


def _finding(path: str, node: Node, severity: Severity, message: str) -> Finding:
    return Finding(path, sp.line_of(node), CHECK_ID, severity, message)


def _is_ui_fn(node: Node) -> bool:
    if name := sp.script_function_name(node) or "":
        is_comp = name[0].isupper() and any(ch.islower() for ch in name) and sp.returns_jsx(node)
        is_hook = len(name) > HOOK_PREFIX_LEN and name.startswith("use") and name[HOOK_PREFIX_LEN].isupper()
        return is_comp or is_hook
    holder = jn.unwrap_hoc_holder(node)
    return holder is not None and holder.type == "export_statement" and sp.returns_jsx(node)


def _in_ui_fn(node: Node, ui_fn_ids: set[int]) -> bool:
    holder = node.parent
    while holder is not None:
        if holder.id in ui_fn_ids:
            return True
        holder = holder.parent
    return False


def _network_findings(parsed: sp.ParsedFile) -> Iterator[Finding]:
    pure = PurePath(parsed.path)
    if "api" in pure.parent.parts or is_in_service_dir(parsed.path) or not parsed.nodes_of(*sp.JSX_KINDS):
        return
    fns = parsed.nodes_of("function_declaration", "arrow_function", "function_expression")
    if not (ui_fns := {fn.id for fn in fns if _is_ui_fn(fn)}):
        return
    for call in parsed.nodes_of("call_expression"):
        if (callee := callee_of(call)) in FETCH_CALLEES and _in_ui_fn(call, ui_fns):
            yield _finding(parsed.path, call, Severity.ERROR, f"direct '{callee}()' in UI component; {NETWORK_FIX}")
    for expr in parsed.nodes_of("new_expression"):
        ctor = "".join((sp.node_text(expr.child_by_field_name("constructor")) or "").split())
        if ctor in NETWORK_CTORS and _in_ui_fn(expr, ui_fns):
            yield _finding(parsed.path, expr, Severity.ERROR, f"direct 'new {ctor}()' in UI component; {NETWORK_FIX}")


def _static_string_attr(value: Node | None) -> str | None:
    if value is None:
        return None
    inner = value.named_children[0] if value.type == "jsx_expression" and len(value.named_children) == 1 else value
    if inner.type == "string":
        return (sp.node_text(inner) or "").strip("\"'")
    if value.type == "jsx_expression" and inner.type == "template_string":
        is_static = not any(c.type == "template_substitution" for c in inner.named_children)
        return (sp.node_text(inner) or "").strip("`") if is_static else None
    return None


def _flagged_href(attrs: dict[str, Node | None]) -> str | None:
    href = _static_string_attr(attrs.get("href"))
    if href is None or not href.startswith("/") or href.startswith(("//", "/api/")):
        return None
    if href.split("?", 1)[0].split("#", 1)[0].lower().endswith(STATIC_FILE_SUFFIXES) or "download" in attrs:
        return None
    target = (_static_string_attr(attrs.get("target")) or "").strip().lower()
    rel_tokens = (_static_string_attr(attrs.get("rel")) or "").lower().split()
    return None if target == "_blank" or "external" in rel_tokens else href


def _anchor_findings(parsed: sp.ParsedFile) -> Iterator[Finding]:
    for elem in parsed.nodes_of(*jn.JSX_OPENING_KINDS):
        if jn.tag_name(elem) == "a" and (href := _flagged_href(jn.jsx_attributes(elem))) is not None:
            yield _finding(parsed.path, elem, Severity.ERROR, f"internal anchor href='{href}'; {LINK_FIX}")


def _lazy_component_names(parsed: sp.ParsedFile) -> set[str]:
    names: set[str] = set()
    for decl in parsed.nodes_of("variable_declarator"):
        t, v = decl.child_by_field_name("name"), decl.child_by_field_name("value")
        if t is None or t.type != "identifier" or v is None or v.type != "call_expression":
            continue
        if callee_of(v) in LAZY_CALLEES and (name := sp.node_text(t)) is not None:
            names.add(name)
    return names


def _references_lazy(node: Node, lazy_names: set[str]) -> bool:
    return bool(lazy_names) and any(
        c.type == "identifier" and sp.node_text(c) in lazy_names for c in sp.subtree_nodes(node)
    )


def _route_object_info(obj: Node, lazy_names: set[str]) -> tuple[bool, Node | None]:
    is_lazy, children_array = _references_lazy(obj, lazy_names), None
    for child in obj.named_children:
        key_node = child.child_by_field_name("key") or child.child_by_field_name("name")
        key = sp.node_text(key_node) if key_node is not None else sp.node_text(child)
        val = child.child_by_field_name("value") if child.type == "pair" else None
        if key == "lazy":
            is_lazy = True
        elif key == "children" and val is not None and val.type == "array":
            children_array = val
    return is_lazy, children_array


def _count_router_array(array_node: Node, lazy_names: set[str]) -> tuple[int, bool]:
    total, has_lazy, pending = 0, False, [array_node]
    while pending:
        infos = [_route_object_info(item, lazy_names) for item in pending.pop().named_children if item.type == "object"]
        total += len(infos)
        has_lazy = has_lazy or any(is_lazy for is_lazy, _ in infos)
        pending.extend(children for _, children in infos if children is not None)
    return total, has_lazy


def _router_call_findings(parsed: sp.ParsedFile, lazy_names: set[str]) -> Iterator[Finding]:
    for call in parsed.nodes_of("call_expression"):
        callee, args = callee_of(call).rsplit(".", 1)[-1], call.child_by_field_name("arguments")
        first = args.named_children[0] if callee in ROUTER_FACTORIES and args and args.named_children else None
        if first is None or first.type != "array":
            continue
        count, has_lazy = _count_router_array(first, lazy_names)
        if count >= MIN_MEGA_ROUTER_ROUTES and not has_lazy:
            msg = f"{callee} defines {count} routes with no lazy loading; {SPLIT_FIX}"
            yield _finding(parsed.path, call, Severity.WARNING, msg)


def _routes_jsx_findings(parsed: sp.ParsedFile, lazy_names: set[str]) -> Iterator[Finding]:
    for elem in parsed.nodes_of("jsx_element"):
        open_tag = elem.child_by_field_name("open_tag")
        if open_tag is None or jn.tag_name(open_tag) != "Routes":
            continue
        routes = [n for n in sp.subtree_nodes(elem) if n.type in jn.JSX_OPENING_KINDS and jn.tag_name(n) == "Route"]
        has_lazy = any("lazy" in jn.jsx_attributes(r) or _references_lazy(r, lazy_names) for r in routes)
        if len(routes) >= MIN_MEGA_ROUTER_ROUTES and not has_lazy:
            msg = f"<Routes> defines {len(routes)} routes with no lazy loading; {SPLIT_FIX}"
            yield _finding(parsed.path, elem, Severity.WARNING, msg)


def check_router_and_ui(parsed: sp.ParsedFile) -> list[Finding]:
    exempt = parsed.language not in SCRIPT_LANGUAGES or parsed.path.endswith(DECLARATION_SUFFIXES)
    if exempt or is_test_path(PurePath(parsed.path)):
        return []
    findings = list(_network_findings(parsed))
    imports_router = any(
        (sp.node_text(s.child_by_field_name("source")) or "").strip("\"'") in REACT_ROUTER_MODULES
        for s in parsed.nodes_of("import_statement")
    )
    if not imports_router:
        return findings
    lazy_names = _lazy_component_names(parsed)
    return [
        *findings,
        *_anchor_findings(parsed),
        *_router_call_findings(parsed, lazy_names),
        *_routes_jsx_findings(parsed, lazy_names),
    ]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="UI Network Isolation and React Router Hygiene",
    summary=(
        "Direct browser network calls (fetch, WebSocket, EventSource, XMLHttpRequest) in JSX/TSX UI components "
        "outside services/, api/, or contract.service_dirs; internal <a href='/...'> tags in React Router files; "
        "and createBrowserRouter/createHashRouter/<Routes> definitions with 6+ routes and zero lazy routes. "
        "Tests and .d.ts are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_router_and_ui),
)
