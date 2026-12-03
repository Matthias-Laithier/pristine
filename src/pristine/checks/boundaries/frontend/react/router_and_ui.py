from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend.jsx_nodes import JSX_OPENING_KINDS, jsx_attributes, tag_name
from pristine.checks.core.placement.service_location import is_in_service_dir
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import JSX_KINDS, ParsedFile, line_of, node_text, subtree_nodes

CHECK_ID = "SAFE-36"
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
JSX_FILE_SUFFIXES = frozenset({".tsx", ".jsx"})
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


def _network_findings(parsed: ParsedFile) -> Iterator[Finding]:
    pure = PurePath(parsed.path)
    if pure.suffix.lower() not in JSX_FILE_SUFFIXES or "api" in pure.parent.parts or is_in_service_dir(parsed.path):
        return
    if not parsed.nodes_of(*JSX_KINDS):
        return
    for call in parsed.nodes_of("call_expression"):
        if (callee := callee_of(call)) in FETCH_CALLEES:
            msg = f"direct '{callee}()' in UI component; {NETWORK_FIX}"
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, msg)
    for expr in parsed.nodes_of("new_expression"):
        ctor = "".join((node_text(expr.child_by_field_name("constructor")) or "").split())
        if ctor in NETWORK_CTORS:
            msg = f"direct 'new {ctor}()' in UI component; {NETWORK_FIX}"
            yield Finding(parsed.path, line_of(expr), CHECK_ID, Severity.ERROR, msg)


def _static_string_attr(value: Node | None) -> str | None:
    if value is None:
        return None
    if value.type == "string":
        return (node_text(value) or "").strip("\"'")
    if value.type != "jsx_expression" or len(value.named_children) != 1:
        return None
    inner = value.named_children[0]
    if inner.type == "string":
        return (node_text(inner) or "").strip("\"'")
    if inner.type == "template_string" and not any(c.type == "template_substitution" for c in inner.named_children):
        return (node_text(inner) or "").strip("`")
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


def _anchor_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for elem in parsed.nodes_of(*JSX_OPENING_KINDS):
        if tag_name(elem) == "a" and (href := _flagged_href(jsx_attributes(elem))) is not None:
            msg = f"internal anchor href='{href}'; {LINK_FIX}"
            yield Finding(parsed.path, line_of(elem), CHECK_ID, Severity.ERROR, msg)


def _lazy_component_names(parsed: ParsedFile) -> set[str]:
    names: set[str] = set()
    for decl in parsed.nodes_of("variable_declarator"):
        target, val = decl.child_by_field_name("name"), decl.child_by_field_name("value")
        if target is None or target.type != "identifier" or val is None or val.type != "call_expression":
            continue
        if callee_of(val) in LAZY_CALLEES and (name := node_text(target)) is not None:
            names.add(name)
    return names


def _references_lazy(node: Node, lazy_names: set[str]) -> bool:
    return bool(lazy_names) and any(c.type == "identifier" and node_text(c) in lazy_names for c in subtree_nodes(node))


def _route_object_info(obj: Node, lazy_names: set[str]) -> tuple[bool, Node | None]:
    is_lazy = _references_lazy(obj, lazy_names)
    children_array: Node | None = None
    for child in obj.named_children:
        key_node = child.child_by_field_name("key") or child.child_by_field_name("name")
        key = node_text(key_node) if key_node is not None else node_text(child)
        val = child.child_by_field_name("value") if child.type == "pair" else None
        if key == "lazy":
            is_lazy = True
        elif key == "children" and val is not None and val.type == "array":
            children_array = val
    return is_lazy, children_array


def _step_router_array(array_node: Node, lazy_names: set[str]) -> tuple[int, bool, list[Node]]:
    count, has_lazy = 0, False
    nested: list[Node] = []
    for item in array_node.named_children:
        if item.type != "object":
            continue
        count += 1
        item_lazy, children = _route_object_info(item, lazy_names)
        has_lazy = has_lazy or item_lazy
        if children is not None:
            nested.append(children)
    return count, has_lazy, nested


def _count_router_array(array_node: Node, lazy_names: set[str]) -> tuple[int, bool]:
    total, has_lazy, pending = 0, False, [array_node]
    while pending:
        step_count, step_lazy, nested = _step_router_array(pending.pop(), lazy_names)
        total += step_count
        has_lazy = has_lazy or step_lazy
        pending.extend(nested)
    return total, has_lazy


def _router_call_findings(parsed: ParsedFile, lazy_names: set[str]) -> Iterator[Finding]:
    for call in parsed.nodes_of("call_expression"):
        callee, args = callee_of(call).rsplit(".", 1)[-1], call.child_by_field_name("arguments")
        if callee not in ROUTER_FACTORIES or args is None or not args.named_children:
            continue
        if args.named_children[0].type != "array":
            continue
        count, has_lazy = _count_router_array(args.named_children[0], lazy_names)
        if count >= MIN_MEGA_ROUTER_ROUTES and not has_lazy:
            msg = f"{callee} defines {count} routes with no lazy loading; {SPLIT_FIX}"
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, msg)


def _routes_jsx_findings(parsed: ParsedFile, lazy_names: set[str]) -> Iterator[Finding]:
    for elem in parsed.nodes_of("jsx_element"):
        open_tag = elem.child_by_field_name("open_tag")
        if open_tag is None or tag_name(open_tag) != "Routes":
            continue
        routes = [n for n in subtree_nodes(elem) if n.type in JSX_OPENING_KINDS and tag_name(n) == "Route"]
        has_lazy = any("lazy" in jsx_attributes(r) or _references_lazy(r, lazy_names) for r in routes)
        if len(routes) >= MIN_MEGA_ROUTER_ROUTES and not has_lazy:
            msg = f"<Routes> defines {len(routes)} routes with no lazy loading; {SPLIT_FIX}"
            yield Finding(parsed.path, line_of(elem), CHECK_ID, Severity.WARNING, msg)


def check_router_and_ui(parsed: ParsedFile) -> list[Finding]:
    if parsed.language not in SCRIPT_LANGUAGES or parsed.path.endswith(DECLARATION_SUFFIXES):
        return []
    if is_test_path(PurePath(parsed.path)):
        return []
    findings = list(_network_findings(parsed))
    imports_router = any(
        (node_text(s.child_by_field_name("source")) or "").strip("\"'") in REACT_ROUTER_MODULES
        for s in parsed.nodes_of("import_statement")
    )
    if not imports_router:
        return findings
    lazy_names = _lazy_component_names(parsed)
    findings.extend(_anchor_findings(parsed))
    findings.extend(_router_call_findings(parsed, lazy_names))
    findings.extend(_routes_jsx_findings(parsed, lazy_names))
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
    run=requiring(mentions_any(REQUIRED_TEXT), check_router_and_ui),
)
