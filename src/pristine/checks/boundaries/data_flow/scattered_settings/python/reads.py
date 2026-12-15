lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.scattered_settings.python.annotations import (
    py_non_comment_children,
    unwrap_parens,
)
from pristine.checks.boundaries.data_flow.scattered_settings.python.bindings import (
    is_in_pytest_hook,
    is_locally_shadowed,
)
from pristine.checks.boundaries.data_flow.scattered_settings.python.expressions import (
    dotted_name,
    first_key_arg,
    is_env_source_expr,
)
from pristine.checks.boundaries.data_flow.scattered_settings.python.forwarding import forwarded_environ_lines
from pristine.checks.boundaries.data_flow.scattered_settings.python.imports import (
    bindings_at,
    defines_settings_class,
    module_string_constants,
    resolved_constant_key,
    scoped_import_bindings,
)
from pristine.checks.boundaries.data_flow.scattered_settings.python.scopes import (
    EnvScopes,
    build_python_scopes,
    env_state_at,
    has_any_env_vars,
)
from pristine.checks.boundaries.data_flow.scattered_settings.rules import (
    is_app_setting,
    is_settings_file,
    is_upper_app_setting,
)
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_calls import qualified_callee

ENVIRONMENT_CALLS = frozenset(
    {
        "os.environ.get",
        "os.environ.pop",
        "os.environ.setdefault",
        "os.environb.get",
        "os.environb.pop",
        "os.environb.setdefault",
        "os.getenv",
        "os.getenvb",
    }
)
DISCARDABLE_ENV_CALLS = frozenset(
    {"os.environ.pop", "os.environ.setdefault", "os.environb.pop", "os.environb.setdefault"}
)
WRITE_TARGETS = {"assignment": "left", "augmented_assignment": "left"}
WRITE_CONTAINERS = frozenset(
    {"expression_list", "pattern_list", "tuple_pattern", "list_pattern", "parenthesized_expression", "list", "tuple"}
)
COMPARISON_ARITY = 2


def _is_written_subscript(node: Node) -> bool:
    current = node
    while (parent := current.parent) is not None and parent.type in WRITE_CONTAINERS:
        current = parent
    return parent is not None and (
        parent.child_by_field_name(WRITE_TARGETS.get(parent.type, "")) == current or parent.type == "delete_statement"
    )


def _unwrap_keys_view(subject: Node) -> Node:
    subject = unwrap_parens(subject) or subject
    if subject.type != "call":
        return subject
    fn = unwrap_parens(subject.child_by_field_name("function"))
    args = subject.child_by_field_name("arguments")
    if (
        fn is not None
        and fn.type == "attribute"
        and node_text(fn.child_by_field_name("attribute")) == "keys"
        and args is not None
        and not py_non_comment_children(args)
        and (obj := fn.child_by_field_name("object")) is not None
    ):
        return obj
    return subject


def _membership_subject_and_key(node: Node) -> tuple[Node | None, Node | None]:
    operands = py_non_comment_children(node)
    if len(operands) != COMPARISON_ARITY or not any(c.type in {"in", "not in"} for c in node.children):
        return None, None
    return _unwrap_keys_view(operands[1]), operands[0]


def _read_subject_and_key(
    parsed: ParsedFile, node: Node, bindings: dict[str, str], shadowed: set[str]
) -> tuple[Node | None, Node | None, bool]:
    if node.type == "comparison_operator":
        subject, key = _membership_subject_and_key(node)
        return subject, key, False
    if node.type == "subscript":
        return (
            (None, None, False)
            if _is_written_subscript(node)
            else (node.child_by_field_name("value"), node.child_by_field_name("subscript"), False)
        )
    fn = unwrap_parens(node.child_by_field_name("function"))
    callee, args = dotted_name(fn) or callee_of(node), node.child_by_field_name("arguments")
    if args is None:
        return None, None, False
    is_discarded = node.parent is not None and node.parent.type in {"expression_statement", "block", "module"}
    qualified = None if callee.split(".", 1)[0] in shadowed else qualified_callee(callee, bindings)
    if qualified in ENVIRONMENT_CALLS:
        return (
            (None, None, False)
            if is_discarded and qualified in DISCARDABLE_ENV_CALLS
            else (None, first_key_arg(args), True)
        )
    attr = parsed.text_of(fn.child_by_field_name("attribute")) if fn is not None and fn.type == "attribute" else None
    if attr in {"get", "pop", "setdefault"} and not (is_discarded and attr in {"pop", "setdefault"}):
        return fn.child_by_field_name("object") if fn is not None else None, first_key_arg(args), False
    return None, None, False


def _resolved_py_key(
    parsed: ParsedFile, node: Node, key_node: Node | None, constants: dict[str, Node], scopes: EnvScopes
) -> str | None:
    key_ident = unwrap_parens(key_node)
    declared_by_scope = {sid: decl for sid, (_, decl) in scopes.items()}
    local_shadowed = (
        key_ident is not None
        and key_ident.type == "identifier"
        and (key_name := parsed.text_of(key_ident)) is not None
        and is_locally_shadowed(parsed, node, key_name, declared_by_scope)
    )
    return resolved_constant_key(parsed, key_node, {} if local_shadowed else constants)


def _node_read_line(
    parsed: ParsedFile,
    node: Node,
    bindings: dict[str, str],
    constants: dict[str, Node],
    scopes: EnvScopes,
    *,
    has_os: bool,
    has_env_vars: bool,
) -> int | None:
    active, proven, shadowed = env_state_at(parsed, node, scopes)
    subject, key_node, is_direct_call = _read_subject_and_key(parsed, node, bindings, shadowed)
    key = _resolved_py_key(parsed, node, key_node, constants, scopes)
    if key is None:
        return None
    if (has_os and is_direct_call) or (
        subject is not None and is_env_source_expr(parsed, subject, bindings, proven, has_os=has_os, shadowed=shadowed)
    ):
        return line_of(node) if is_app_setting(key) else None
    if (
        (has_env_vars or has_os)
        and subject is not None
        and is_upper_app_setting(key, allow_wsgi=True)
        and is_env_source_expr(parsed, subject, bindings, active, has_os=has_os, shadowed=shadowed)
    ):
        return line_of(node)
    return None


def _any_os_binding(module_bindings: dict[str, str], local_bindings: dict[int, dict[str, str]]) -> bool:
    all_vals = list(module_bindings.values()) + [v for b in local_bindings.values() for v in b.values()]
    return any(value == "os" or value.startswith("os.") for value in all_vals)


def python_read_lines(parsed: ParsedFile) -> list[int]:
    if parsed.is_test or is_settings_file(parsed):
        return []
    module_bindings, local_bindings = scoped_import_bindings(parsed)
    if defines_settings_class(parsed, module_bindings):
        return []
    has_os = _any_os_binding(module_bindings, local_bindings)
    scopes = build_python_scopes(parsed, module_bindings, local_bindings, has_os=has_os)
    has_env_vars = has_any_env_vars(scopes)
    if not has_os and not has_env_vars:
        return []
    constants = module_string_constants(parsed)
    lines: set[int] = set(forwarded_environ_lines(parsed, module_bindings, local_bindings, scopes, has_os=has_os))
    for node in parsed.nodes_of("call", "subscript", "comparison_operator"):
        if is_in_pytest_hook(node):
            continue
        node_bindings = bindings_at(node, module_bindings, local_bindings)
        found = _node_read_line(
            parsed, node, node_bindings, constants, scopes, has_os=has_os, has_env_vars=has_env_vars
        )
        if found is not None:
            lines.add(found)
    return sorted(lines)
