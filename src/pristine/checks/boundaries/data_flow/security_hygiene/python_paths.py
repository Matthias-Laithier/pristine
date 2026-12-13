from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.security_hygiene.patterns import error_finding
from pristine.reports.findings import Finding
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, module_statements, node_text, owned_nodes
from pristine.syntax.python_calls import qualified_callee

MIN_JOIN_ARGS = 2
ROUTE_METHODS = frozenset({"get", "post", "put", "patch", "delete", "options", "head", "api_route", "route"})
ROUTE_RECEIVERS = frozenset({"app", "router", "bp"})
ROUTE_RECEIVER_SUFFIXES = ("_app", "_router", "_bp")
WEB_FRAMEWORKS = frozenset({"fastapi", "starlette", "flask", "litestar", "sanic", "quart", "aiohttp", "bottle"})
IGNORED_ROUTE_PARAMS = frozenset({"self", "cls", "request", "response", "req", "res", "db", "session"})
SCOPE_BREAK_KINDS = frozenset({"function_definition", "lambda"})
PATH_JOIN_CALLS = frozenset({"os.path.join", "posixpath.join", "ntpath.join"})
PATH_CTORS = frozenset({"Path", "pathlib.Path", "PurePath", "pathlib.PurePath"})
TRAVERSAL_FIX = "resolve the path and verify containment with is_relative_to(), startswith(), or os.path.commonpath()"


def _is_route_decorated(decorated: Node, bindings: dict[str, str], *, has_web: bool) -> bool:
    for child in decorated.named_children:
        if child.type != "decorator" or not child.named_children or (expr := child.named_children[0]).type != "call":
            continue
        receiver, dot, method = (callee := callee_of(expr)).rpartition(".")
        if not dot or method not in ROUTE_METHODS:
            continue
        qualified = qualified_callee(callee, bindings)
        if qualified is not None and qualified.partition(".")[0] not in WEB_FRAMEWORKS:
            continue
        tail = receiver.rsplit(".", 1)[-1].lower()
        if tail in ROUTE_RECEIVERS or tail.endswith(ROUTE_RECEIVER_SUFFIXES) or has_web:
            return True
    return False


def _param_name(param: Node) -> str:
    if param.type == "identifier":
        return node_text(param) or ""
    return (node_text(param.child_by_field_name("name")) or "") or (
        node_text(param.named_children[0]) or "" if param.named_children else ""
    )


def _route_param_names(function: Node) -> set[str]:
    params = function.child_by_field_name("parameters")
    if params is None:
        return set()
    return {n for p in params.named_children if (n := _param_name(p)) and n not in IGNORED_ROUTE_PARAMS}


def _is_path_root(node: Node | None, path_vars: set[str], bindings: dict[str, str]) -> bool:
    if node is None:
        return False
    if node.type == "call":
        return (c := callee_of(node)) in PATH_CTORS or (qualified_callee(c, bindings) or "") in PATH_CTORS
    if node.type == "identifier":
        return (node_text(node) or "") in path_vars
    return (
        node.type == "binary_operator"
        and node_text(node.child_by_field_name("operator")) == "/"
        and _is_path_root(node.child_by_field_name("left"), path_vars, bindings)
    )


def _first_param_ref(nodes: list[Node], params: set[str]) -> str | None:
    return next((n for a in nodes if a.type == "identifier" and (n := node_text(a) or "") in params), None)


def _route_path_param(node: Node, params: set[str], path_vars: set[str], bindings: dict[str, str]) -> str | None:
    if (
        node.type == "binary_operator"
        and node_text(node.child_by_field_name("operator")) == "/"
        and _is_path_root(node.child_by_field_name("left"), path_vars, bindings)
    ):
        right = node.child_by_field_name("right")
        return _first_param_ref([] if right is None else [right], params)
    if node.type != "call":
        return None
    qualified = qualified_callee(callee := callee_of(node), bindings) or callee
    args = [] if (args_node := node.child_by_field_name("arguments")) is None else args_node.named_children
    if (qualified in PATH_JOIN_CALLS or qualified in PATH_CTORS) and len(args) >= MIN_JOIN_ARGS:
        return _first_param_ref(args[1:], params)
    return _first_param_ref(args, params) if callee.endswith(".joinpath") else None


def _has_py_containment(fn: Node, params: set[str]) -> bool:
    has_resolve = False
    has_relative = False
    for node in owned_nodes(fn, SCOPE_BREAK_KINDS):
        if node.type != "call":
            continue
        callee = callee_of(node)
        receiver, _, tail = callee.rpartition(".")
        if tail == "commonpath":
            return True
        if tail == "resolve":
            has_resolve = True
        elif tail == "is_relative_to":
            has_relative = True
        elif tail == "startswith" and receiver not in params:
            return True
    return has_resolve and has_relative


def _track_path_var(node: Node, path_vars: set[str], bindings: dict[str, str]) -> None:
    if (
        node.type == "assignment"
        and (left := node.child_by_field_name("left")) is not None
        and left.type == "identifier"
        and _is_path_root(node.child_by_field_name("right"), path_vars, bindings)
    ):
        path_vars.add(node_text(left) or "")


def _scan_route_body(
    parsed: ParsedFile, fn: Node, params: set[str], module_paths: set[str], bindings: dict[str, str]
) -> Iterator[Finding]:
    path_vars, reported = set(module_paths), set[int]()
    for node in owned_nodes(fn, SCOPE_BREAK_KINDS):
        _track_path_var(node, path_vars, bindings)
        if (param := _route_path_param(node, params, path_vars, bindings)) is not None and line_of(
            node
        ) not in reported:
            reported.add(line_of(node))
            yield error_finding(
                parsed.path, node, f"unvalidated path join with route parameter '{param}'; {TRAVERSAL_FIX}"
            )


def scan_python_paths(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    if "decorated_definition" not in parsed.nodes_by_type or not any(t in parsed.text for t in ("Path", "join")):
        return
    if not (decorated_nodes := parsed.nodes_of("decorated_definition")):
        return
    has_web = any(target.partition(".")[0] in WEB_FRAMEWORKS for target in bindings.values())
    module_paths: set[str] = set()
    for stmt in module_statements(parsed.root):
        _track_path_var(stmt, module_paths, bindings)
    for decorated in decorated_nodes:
        fn = decorated.child_by_field_name("definition")
        if (
            fn is None
            or fn.type != "function_definition"
            or not _is_route_decorated(decorated, bindings, has_web=has_web)
        ):
            continue
        if (params := _route_param_names(fn)) and not _has_py_containment(fn, params):
            yield from _scan_route_body(parsed, fn, params, module_paths, bindings)
