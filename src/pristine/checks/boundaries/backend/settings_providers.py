from collections.abc import Callable, Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of
from pristine.syntax.python_calls import keyword_values, positional_arguments, qualified_callee
from pristine.syntax.python_scopes import is_method, own_nodes

STOP_SCOPE_KINDS = frozenset({"function_definition", "lambda", "class_definition"})
PROVIDER_NAMES = frozenset({"get_settings", "get_config", "load_settings"})
SETTINGS_MODULE_MARKERS = ("settings", "config")
BASE_SETTINGS_TARGET = "pydantic_settings.BaseSettings"


def call_arg_or_kw(call: Node, key: str, *, prefer_kw: bool = False) -> Node | None:
    arguments = call.child_by_field_name("arguments")
    if arguments is None:
        return None
    children = [c for c in arguments.named_children if c.type != "comment"]
    kw = keyword_values(children).get(key)
    if prefer_kw and kw is not None:
        return kw
    positional = positional_arguments(children)
    return positional[0] if positional else kw


def _class_bases(parsed: ParsedFile, definition: Node) -> tuple[str, tuple[str, ...]]:
    bases = definition.child_by_field_name("superclasses")
    return (
        parsed.text_of(definition.child_by_field_name("name")) or "",
        tuple(parsed.text_of(b) or "" for b in (() if bases is None else bases.named_children)),
    )


def local_settings_classes(parsed: ParsedFile, bindings: dict[str, str]) -> frozenset[str]:
    classes = [_class_bases(parsed, d) for d in parsed.nodes_of("class_definition")]
    found = {
        name for name, bases in classes if any(qualified_callee(b, bindings) == BASE_SETTINGS_TARGET for b in bases)
    }
    while added := {name for name, bases in classes if name not in found and not found.isdisjoint(bases)}:
        found.update(added)
    return frozenset(found)


def _is_settings_module(module_text: str) -> bool:
    lowered = module_text.lower()
    return (
        lowered == "pydantic_settings"
        or lowered.startswith("pydantic_settings.")
        or any(marker in lowered for marker in SETTINGS_MODULE_MARKERS)
    )


def _settings_import_names(parsed: ParsedFile, node: Node) -> list[str]:
    names: list[str] = []
    for entry in node.children_by_field_name("name"):
        imported = parsed.text_of(entry.child_by_field_name("name")) or parsed.text_of(entry) or ""
        if imported.endswith("Settings"):
            names.append(parsed.text_of(entry.child_by_field_name("alias")) or imported)
    return names


def imported_settings_classes(parsed: ParsedFile) -> frozenset[str]:
    return frozenset(
        name
        for node in parsed.nodes_of("import_from_statement")
        if _is_settings_module(parsed.text_of(node.child_by_field_name("module_name")) or "")
        for name in _settings_import_names(parsed, node)
    )


def _is_zero_maxsize(parsed: ParsedFile, expr: Node) -> bool:
    if expr.type != "call":
        return False
    maxsize = call_arg_or_kw(expr, "maxsize", prefer_kw=True)
    return maxsize is not None and (parsed.text_of(maxsize) or "").strip("() ") in {"0", "False"}


def has_cache_decorator(parsed: ParsedFile, function: Node, bindings: dict[str, str]) -> bool:
    parent = function.parent
    if parent is None or parent.type != "decorated_definition":
        return False
    for child in parent.named_children:
        if child.type != "decorator" or not child.named_children:
            continue
        expr = child.named_children[0]
        raw = callee_of(expr) if expr.type == "call" else (parsed.text_of(expr) or "")
        q = qualified_callee(raw, bindings)
        if q == "functools.cache" or (q == "functools.lru_cache" and not _is_zero_maxsize(parsed, expr)):
            return True
    return False


def _depends_target(parsed: ParsedFile, call: Node) -> str | None:
    if callee_of(call).rsplit(".", 1)[-1] != "Depends":
        return None
    target = call_arg_or_kw(call, "dependency")
    return parsed.text_of(target) if target is not None and target.type == "identifier" else None


def _route_usage_names(parsed: ParsedFile, is_route: Callable[[Node], bool]) -> set[str]:
    depends = (
        {name for call in parsed.nodes_of("call") if (name := _depends_target(parsed, call)) is not None}
        if "Depends" in parsed.text
        else set[str]()
    )
    route_fns = [
        fn
        for dec in parsed.nodes_of("decorated_definition")
        if (fn := dec.child_by_field_name("definition")) is not None
        and fn.type == "function_definition"
        and is_route(fn)
    ]
    return depends | {
        callee_of(node) for fn in route_fns for node in own_nodes(fn, STOP_SCOPE_KINDS) if node.type == "call"
    }


def _assigned_settings_target(parsed: ParsedFile, node: Node, targets: frozenset[str]) -> str | None:
    left, right = node.child_by_field_name("left"), node.child_by_field_name("right")
    return parsed.text_of(left) if right is not None and right.type == "call" and callee_of(right) in targets else None


def _returns_settings_value(parsed: ParsedFile, node: Node, targets: frozenset[str], assigned: set[str]) -> bool:
    if not node.named_children:
        return False
    value = node.named_children[0]
    return (value.type == "call" and callee_of(value) in targets) or (parsed.text_of(value) or "") in assigned


def _settings_instantiation(parsed: ParsedFile, body: Node, targets: frozenset[str]) -> tuple[str | None, bool]:
    body_text = parsed.text_of(body) or ""
    if not any(target in body_text for target in targets):
        return None, False
    first_hit: str | None = None
    assigned: set[str] = set()
    returned = False
    for node in own_nodes(body, STOP_SCOPE_KINDS):
        if node.type == "call" and (callee := callee_of(node)) in targets:
            first_hit = first_hit or callee
        elif node.type == "assignment" and (name := _assigned_settings_target(parsed, node, targets)) is not None:
            assigned.add(name)
        elif node.type == "return_statement" and _returns_settings_value(parsed, node, targets, assigned):
            returned = True
    return first_hit, returned


def _provider_finding(path: str, check_id: str, function: Node, fn_name: str, settings_name: str) -> Finding:
    msg = (
        f"uncached settings provider '{fn_name}' instantiates '{settings_name}()' on every call; "
        "decorate with @lru_cache so .env is parsed once"
    )
    return Finding(path, line_of(function), check_id, Severity.ERROR, msg)


def _uncached_provider_finding(
    parsed: ParsedFile, check_id: str, function: Node, targets: tuple[frozenset[str], frozenset[str]], used: set[str]
) -> Finding | None:
    if (body := function.child_by_field_name("body")) is None:
        return None
    fn_name = parsed.text_of(function.child_by_field_name("name")) or ""
    local_settings, imported_settings = targets
    if local_settings:
        local_hit, returns_local = _settings_instantiation(parsed, body, local_settings)
        if local_hit is not None and (returns_local or fn_name in PROVIDER_NAMES or fn_name in used):
            return _provider_finding(parsed.path, check_id, function, fn_name, local_hit)
    if (
        imported_settings
        and fn_name in PROVIDER_NAMES
        and fn_name in used
        and (imported_hit := _settings_instantiation(parsed, body, imported_settings)[0]) is not None
    ):
        return _provider_finding(parsed.path, check_id, function, fn_name, imported_hit)
    return None


def provider_findings(
    parsed: ParsedFile,
    check_id: str,
    bindings: dict[str, str],
    local_settings: frozenset[str],
    is_route: Callable[[Node], bool],
) -> Iterator[Finding]:
    if not (functions := parsed.nodes_of("function_definition")):
        return
    imported_settings = imported_settings_classes(parsed)
    if not local_settings and (not imported_settings or not any(name in parsed.text for name in PROVIDER_NAMES)):
        return
    used, targets = _route_usage_names(parsed, is_route), (local_settings, imported_settings)
    for function in functions:
        if is_method(function) or is_route(function) or has_cache_decorator(parsed, function, bindings):
            continue
        if (finding := _uncached_provider_finding(parsed, check_id, function, targets, used)) is not None:
            yield finding
