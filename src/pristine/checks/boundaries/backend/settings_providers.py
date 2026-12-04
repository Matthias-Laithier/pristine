from collections.abc import Callable, Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_calls import keyword_values, positional_arguments, qualified_callee
from pristine.syntax.python_scopes import is_method, own_nodes

STOP_SCOPE_KINDS = frozenset({"function_definition", "lambda", "class_definition"})
PROVIDER_NAMES = frozenset({"get_settings", "get_config", "load_settings"})
SETTINGS_MODULE_MARKERS = ("settings", "config")
BASE_SETTINGS_TARGET = "pydantic_settings.BaseSettings"


def _class_bases(definition: Node) -> tuple[str, tuple[str, ...]]:
    name = node_text(definition.child_by_field_name("name")) or ""
    bases = definition.child_by_field_name("superclasses")
    return name, tuple(node_text(base) or "" for base in ([] if bases is None else bases.named_children))


def _inherits_base_settings(bases: tuple[str, ...], bindings: dict[str, str]) -> bool:
    return any(qualified_callee(base, bindings) == BASE_SETTINGS_TARGET for base in bases)


def _inherits_any(bases: tuple[str, ...], names: set[str]) -> bool:
    return any(base in names for base in bases)


def local_settings_classes(parsed: ParsedFile, bindings: dict[str, str]) -> frozenset[str]:
    classes = [_class_bases(definition) for definition in parsed.nodes_of("class_definition")]
    found = {name for name, bases in classes if _inherits_base_settings(bases, bindings)}
    while added := {name for name, bases in classes if name not in found and _inherits_any(bases, found)}:
        found.update(added)
    return frozenset(found)


def _is_settings_module(module_text: str) -> bool:
    lowered = module_text.lower()
    return (
        lowered == "pydantic_settings"
        or lowered.startswith("pydantic_settings.")
        or any(marker in lowered for marker in SETTINGS_MODULE_MARKERS)
    )


def _settings_import_names(node: Node) -> list[str]:
    names: list[str] = []
    for entry in node.children_by_field_name("name"):
        imported = node_text(entry.child_by_field_name("name")) or node_text(entry) or ""
        if imported.endswith("Settings"):
            names.append(node_text(entry.child_by_field_name("alias")) or imported)
    return names


def imported_settings_classes(parsed: ParsedFile) -> frozenset[str]:
    return frozenset(
        name
        for node in parsed.nodes_of("import_from_statement")
        if _is_settings_module(node_text(node.child_by_field_name("module_name")) or "")
        for name in _settings_import_names(node)
    )


def _is_zero_maxsize(expr: Node) -> bool:
    if expr.type != "call":
        return False
    arguments = expr.child_by_field_name("arguments")
    children = [] if arguments is None else [c for c in arguments.named_children if c.type != "comment"]
    maxsize = keyword_values(children).get("maxsize")
    if maxsize is None:
        positional = positional_arguments(children)
        maxsize = positional[0] if positional else None
    return maxsize is not None and (node_text(maxsize) or "").strip("() ") in {"0", "False"}


def _has_cache_decorator(function: Node, bindings: dict[str, str]) -> bool:
    parent = function.parent
    if parent is None or parent.type != "decorated_definition":
        return False
    for child in parent.named_children:
        if child.type != "decorator" or not child.named_children:
            continue
        expr = child.named_children[0]
        raw = callee_of(expr) if expr.type == "call" else (node_text(expr) or "")
        qualified = qualified_callee(raw, bindings)
        if qualified == "functools.cache" or (qualified == "functools.lru_cache" and not _is_zero_maxsize(expr)):
            return True
    return False


def _depends_target(call: Node) -> str | None:
    if callee_of(call).rsplit(".", 1)[-1] != "Depends":
        return None
    arguments = call.child_by_field_name("arguments")
    children = [] if arguments is None else [c for c in arguments.named_children if c.type != "comment"]
    positional = positional_arguments(children)
    target = positional[0] if positional else keyword_values(children).get("dependency")
    return node_text(target) if target is not None and target.type == "identifier" else None


def _route_usage_names(parsed: ParsedFile, is_route: Callable[[Node], bool]) -> set[str]:
    depends = {name for call in parsed.nodes_of("call") if (name := _depends_target(call)) is not None}
    route_calls = {
        callee_of(node)
        for fn in parsed.nodes_of("function_definition")
        if is_route(fn)
        for node in own_nodes(fn, STOP_SCOPE_KINDS)
        if node.type == "call"
    }
    return depends | route_calls


def _assigned_settings_target(node: Node, targets: frozenset[str]) -> str | None:
    left, right = node.child_by_field_name("left"), node.child_by_field_name("right")
    if right is not None and right.type == "call" and callee_of(right) in targets:
        return node_text(left)
    return None


def _returns_settings_value(node: Node, targets: frozenset[str], assigned: set[str]) -> bool:
    if not node.named_children:
        return False
    value = node.named_children[0]
    return (value.type == "call" and callee_of(value) in targets) or (node_text(value) or "") in assigned


def _settings_instantiation(body: Node, targets: frozenset[str]) -> tuple[str | None, bool]:
    first_hit: str | None = None
    assigned: set[str] = set()
    returned = False
    for node in own_nodes(body, STOP_SCOPE_KINDS):
        if node.type == "call" and callee_of(node) in targets:
            first_hit = first_hit or callee_of(node)
        elif node.type == "assignment" and (name := _assigned_settings_target(node, targets)) is not None:
            assigned.add(name)
        elif node.type == "return_statement" and _returns_settings_value(node, targets, assigned):
            returned = True
    return first_hit, returned


def _provider_finding(path: str, check_id: str, function: Node, fn_name: str, settings_name: str) -> Finding:
    message = (
        f"uncached settings provider '{fn_name}' instantiates '{settings_name}()' on every call; "
        "decorate with @lru_cache so .env is parsed once"
    )
    return Finding(path, line_of(function), check_id, Severity.ERROR, message)


def _uncached_provider_finding(
    path: str,
    check_id: str,
    function: Node,
    local_settings: frozenset[str],
    imported_settings: frozenset[str],
    used: set[str],
) -> Finding | None:
    body = function.child_by_field_name("body")
    if body is None:
        return None
    fn_name = node_text(function.child_by_field_name("name")) or ""
    local_hit, returns_local = _settings_instantiation(body, local_settings)
    if local_hit is not None and (returns_local or fn_name in PROVIDER_NAMES or fn_name in used):
        return _provider_finding(path, check_id, function, fn_name, local_hit)
    imported_hit, _ = _settings_instantiation(body, imported_settings)
    if imported_hit is not None and fn_name in PROVIDER_NAMES and fn_name in used:
        return _provider_finding(path, check_id, function, fn_name, imported_hit)
    return None


def provider_findings(
    parsed: ParsedFile,
    check_id: str,
    bindings: dict[str, str],
    local_settings: frozenset[str],
    is_route: Callable[[Node], bool],
) -> Iterator[Finding]:
    imported_settings = imported_settings_classes(parsed)
    if not local_settings and not imported_settings:
        return
    used = _route_usage_names(parsed, is_route)
    for function in parsed.nodes_of("function_definition"):
        if is_method(function) or is_route(function) or _has_cache_decorator(function, bindings):
            continue
        finding = _uncached_provider_finding(parsed.path, check_id, function, local_settings, imported_settings, used)
        if finding is not None:
            yield finding
