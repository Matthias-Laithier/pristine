from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.checks.core.placement.service_location import is_in_service_dir
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax import parsing as sp

CHECK_ID = "SAFE-36"
MIN_MEGA_ROUTER_ROUTES = 6
NET_CTOR_NAMES = ("WebSocket", "EventSource", "XMLHttpRequest")
NETWORK_CTORS = frozenset({f"{p}{c}" for p in ("", "window.", "globalThis.") for c in NET_CTOR_NAMES})
REACT_ROUTER_MODULES = frozenset({"react-router", "react-router-dom"})
ROUTER_FACTORIES = frozenset({"createBrowserRouter", "createHashRouter"})
LAZY_CALLEES = frozenset({"lazy", "React.lazy"})
STATIC_FILE_SUFFIXES = (".pdf", ".csv", ".zip", ".png", ".svg", ".json")
NETWORK_FIX = "move network calls to services/ or api/"
LINK_FIX = 'use React Router <Link to="..."> instead of an internal <a href="..."> to avoid full page reloads'
SPLIT_FIX = "code-split large route tables with lazy route modules or React.lazy"


def _finding(path: str, node: Node, severity: Severity, message: str) -> Finding:
    return Finding(path, sp.line_of(node), CHECK_ID, severity, message)


def _is_ui_fn(parsed: sp.ParsedFile, node: Node, cache: dict[int, bool]) -> bool:
    if (is_ui := cache.get(node.id)) is None:
        is_ui = cache[node.id] = jn.scope_role(parsed, node, require_jsx_for_named=True)[0] is not None
    return is_ui


def _in_ui_fn(parsed: sp.ParsedFile, node: Node, cache: dict[int, bool]) -> bool:
    holder = node.parent
    while holder is not None:
        if holder.type in jn.SCRIPT_FN_KINDS and _is_ui_fn(parsed, holder, cache):
            return True
        holder = holder.parent
    return False


def _network_findings(parsed: sp.ParsedFile) -> Iterator[Finding]:
    text, cache = parsed.text, dict[int, bool]()
    for call in parsed.nodes_of("call_expression") if "fetch" in text else ():
        if (callee := jn.callee_text(parsed, call)) in jn.FETCH_CALLEES and _in_ui_fn(parsed, call, cache):
            yield _finding(parsed.path, call, Severity.ERROR, f"direct '{callee}()' in UI component; {NETWORK_FIX}")
    for expr in parsed.nodes_of("new_expression") if any(name in text for name in NET_CTOR_NAMES) else ():
        ctor = jn.compact_of(parsed, expr.child_by_field_name("constructor"))
        if ctor in NETWORK_CTORS and _in_ui_fn(parsed, expr, cache):
            yield _finding(parsed.path, expr, Severity.ERROR, f"direct 'new {ctor}()' in UI component; {NETWORK_FIX}")


def _static_string_attr(parsed: sp.ParsedFile, value: Node | None) -> str | None:
    if value is None:
        return None
    inner = value.named_child(0) if value.type == "jsx_expression" and value.named_child_count == 1 else value
    if inner is None:
        return None
    if inner.type == "string":
        return (parsed.text_of(inner) or "").strip("\"'")
    if value.type == "jsx_expression" and inner.type == "template_string" and jn.is_static_template(inner):
        return (parsed.text_of(inner) or "").strip("`")
    return None


def _flagged_href(parsed: sp.ParsedFile, attrs: dict[str, Node | None]) -> str | None:
    href = _static_string_attr(parsed, attrs.get("href"))
    if href is None or not href.startswith("/") or href.startswith(("//", "/api/")):
        return None
    if href.split("?", 1)[0].split("#", 1)[0].lower().endswith(STATIC_FILE_SUFFIXES) or "download" in attrs:
        return None
    target = (_static_string_attr(parsed, attrs.get("target")) or "").strip().lower()
    rel_tokens = (_static_string_attr(parsed, attrs.get("rel")) or "").lower().split()
    return None if target == "_blank" or "external" in rel_tokens else href


def _anchor_findings(parsed: sp.ParsedFile) -> Iterator[Finding]:
    for elem in jn.jsx_openings(parsed):
        if (
            jn.tag_name(elem, parsed) == "a"
            and (href := _flagged_href(parsed, jn.jsx_attributes(elem, parsed))) is not None
        ):
            yield _finding(parsed.path, elem, Severity.ERROR, f"internal anchor href='{href}'; {LINK_FIX}")


def _references_lazy(parsed: sp.ParsedFile, node: Node, lazy_names: set[str]) -> bool:
    return bool(lazy_names) and any(
        c.type == "identifier" and parsed.text_of(c) in lazy_names for c in sp.subtree_nodes(node)
    )


def _route_object_info(parsed: sp.ParsedFile, obj: Node, lazy_names: set[str]) -> tuple[bool, Node | None]:
    is_lazy, children_array = _references_lazy(parsed, obj, lazy_names), None
    for child in obj.named_children:
        key_node = child.child_by_field_name("key") or child.child_by_field_name("name")
        key = parsed.text_of(key_node if key_node is not None else child)
        val = child.child_by_field_name("value") if child.type == "pair" else None
        if key == "lazy":
            is_lazy = True
        elif key == "children" and val is not None and val.type == "array":
            children_array = val
    return is_lazy, children_array


def _count_router_array(parsed: sp.ParsedFile, array_node: Node, lazy_names: set[str]) -> tuple[int, bool]:
    total, has_lazy, pending = 0, False, [array_node]
    while pending:
        infos = [_route_object_info(parsed, i, lazy_names) for i in pending.pop().named_children if i.type == "object"]
        total += len(infos)
        has_lazy = has_lazy or any(lazy for lazy, _ in infos)
        pending.extend(children for _, children in infos if children is not None)
    return total, has_lazy


def _router_call_findings(parsed: sp.ParsedFile, lazy_names: set[str]) -> Iterator[Finding]:
    for call in parsed.nodes_of("call_expression"):
        callee = jn.callee_text(parsed, call).rsplit(".", 1)[-1]
        args = call.child_by_field_name("arguments") if callee in ROUTER_FACTORIES else None
        first = args.named_child(0) if args is not None and args.named_child_count else None
        if first is None or first.type != "array":
            continue
        count, has_lazy = _count_router_array(parsed, first, lazy_names)
        if count >= MIN_MEGA_ROUTER_ROUTES and not has_lazy:
            yield _finding(
                parsed.path,
                call,
                Severity.WARNING,
                f"{callee} defines {count} routes with no lazy loading; {SPLIT_FIX}",
            )


def _routes_jsx_findings(parsed: sp.ParsedFile, lazy_names: set[str]) -> Iterator[Finding]:
    for elem in parsed.nodes_of("jsx_element"):
        open_tag = elem.child_by_field_name("open_tag")
        if open_tag is None or jn.tag_name(open_tag, parsed) != "Routes":
            continue
        routes = [
            n for n in sp.subtree_nodes(elem) if n.type in jn.JSX_OPENING_KINDS and jn.tag_name(n, parsed) == "Route"
        ]
        has_lazy = any(
            "lazy" in jn.jsx_attributes(r, parsed) or _references_lazy(parsed, r, lazy_names) for r in routes
        )
        if len(routes) >= MIN_MEGA_ROUTER_ROUTES and not has_lazy:
            yield _finding(
                parsed.path,
                elem,
                Severity.WARNING,
                f"<Routes> defines {len(routes)} routes with no lazy loading; {SPLIT_FIX}",
            )


def check_router_and_ui(parsed: sp.ParsedFile) -> list[Finding]:
    if not jn.is_eligible(parsed, jn.SCRIPT_LANGUAGES_SET, skip_tests=True):
        return []
    text = parsed.text
    has_net = "<" in text and ("fetch" in text or any(name in text for name in NET_CTOR_NAMES))
    has_router = "react-router" in text
    if not has_net and not has_router:
        return []
    scan_network = has_net and jn.has_jsx(parsed) and "api" not in parsed.pure_path.parent.parts
    findings = list(_network_findings(parsed)) if scan_network else []
    if findings and is_in_service_dir(parsed.path):
        findings.clear()
    imports_router = has_router and any(
        (parsed.text_of(s.child_by_field_name("source")) or "").strip("\"'") in REACT_ROUTER_MODULES
        for s in parsed.nodes_of("import_statement")
    )
    if not imports_router:
        return findings
    has_jsx = "<" in text and jn.has_jsx(parsed)
    if has_jsx and "href" in text:
        findings.extend(_anchor_findings(parsed))
    check_calls = "createBrowserRouter" in text or "createHashRouter" in text
    check_routes = has_jsx and "Routes" in text and "Route" in text
    if check_calls or check_routes:
        lazy_names = jn.assigned_call_names(parsed, LAZY_CALLEES) if "lazy" in text else set()
        findings.extend(_router_call_findings(parsed, lazy_names) if check_calls else ())
        findings.extend(_routes_jsx_findings(parsed, lazy_names) if check_routes else ())
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="UI Network Isolation and React Router Hygiene",
    summary=(
        "Direct browser network calls (fetch, WebSocket, EventSource, XMLHttpRequest) in JSX/TSX UI components "
        "outside services/, api/, or contract.service_dirs; internal <a href='/...'> tags in React Router files; "
        "and createBrowserRouter/createHashRouter/<Routes> definitions with 6+ routes and zero lazy routes. "
        "Tests and .d.ts are exempt."
    ),
    run=check_router_and_ui,
)
