from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.security_hygiene.patterns import error_finding, is_secret_env_key
from pristine.checks.boundaries.data_flow.security_hygiene.python_errors import scan_python_http_errors
from pristine.reports.findings import Finding
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, node_text
from pristine.syntax.python_calls import keyword_values, positional_arguments, qualified_callee
from pristine.syntax.python_strings import is_constant_string

ENV_GET_CALLS = frozenset({"os.getenv", "os.environ.get"})
MIN_TWO_ARGS = 2
FALLBACK_FIX = "require the secret from the environment or secret manager without a hardcoded fallback"


def _non_empty_py_string(node: Node | None) -> str | None:
    if node is None or not is_constant_string(node):
        return None
    content = (node_text(node) or "").strip("'\"")
    return content if content else None


def _is_env_get_call(node: Node, bindings: dict[str, str]) -> bool:
    if node.type != "call":
        return False
    callee = callee_of(node)
    return callee in ENV_GET_CALLS or qualified_callee(callee, bindings) in ENV_GET_CALLS


def _env_call_key_and_default(call: Node) -> tuple[str | None, Node | None]:
    args_node = call.child_by_field_name("arguments")
    if args_node is None:
        return None, None
    args = args_node.named_children
    positional = positional_arguments(args)
    if not positional:
        return None, None
    key = _non_empty_py_string(positional[0])
    default = positional[1] if len(positional) >= MIN_TWO_ARGS else keyword_values(args).get("default")
    return key, default


def _settings_default_literal(value: Node | None) -> str | None:
    if (direct := _non_empty_py_string(value)) is not None:
        return direct
    if value is None or value.type != "call":
        return None
    tail = callee_of(value).rsplit(".", 1)[-1]
    args_node = value.child_by_field_name("arguments")
    if args_node is None:
        return None
    args = args_node.named_children
    positional = positional_arguments(args)
    if tail == "SecretStr" and positional:
        return _non_empty_py_string(positional[0])
    if tail == "Field":
        target = positional[0] if positional else keyword_values(args).get("default")
        return _non_empty_py_string(target)
    return None


def _is_base_settings_class(cls: Node, bindings: dict[str, str]) -> bool:
    bases = cls.child_by_field_name("superclasses")
    if bases is None:
        return False
    for base in bases.named_children:
        raw = node_text(base) or ""
        qualified = qualified_callee(raw, bindings) or raw
        if qualified.rsplit(".", 1)[-1] == "BaseSettings":
            return True
    return False


def _py_env_fallback_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for call in parsed.nodes_of("call"):
        if not _is_env_get_call(call, bindings):
            continue
        key, default = _env_call_key_and_default(call)
        if key is not None and is_secret_env_key(key) and _non_empty_py_string(default) is not None:
            yield error_finding(parsed.path, call, f"hardcoded fallback default for secret '{key}'; {FALLBACK_FIX}")
    for expr in parsed.nodes_of("boolean_operator"):
        if node_text(expr.child_by_field_name("operator")) != "or":
            continue
        left, right = expr.child_by_field_name("left"), expr.child_by_field_name("right")
        if left is None or not _is_env_get_call(left, bindings) or _non_empty_py_string(right) is None:
            continue
        key, _ = _env_call_key_and_default(left)
        if key is not None and is_secret_env_key(key):
            yield error_finding(parsed.path, expr, f"hardcoded fallback default for secret '{key}'; {FALLBACK_FIX}")


def _settings_field_finding(parsed: ParsedFile, stmt: Node) -> Finding | None:
    if stmt.type == "expression_statement":
        if not stmt.named_child_count:
            return None
        assign = stmt.named_child(0)
    else:
        assign = stmt
    if assign.type != "assignment":
        return None
    left = assign.child_by_field_name("left")
    name = node_text(left) if left is not None and left.type == "identifier" else None
    if (
        name is None
        or not is_secret_env_key(name)
        or _settings_default_literal(assign.child_by_field_name("right")) is None
    ):
        return None
    return error_finding(parsed.path, assign, f"hardcoded default on BaseSettings secret '{name}'; {FALLBACK_FIX}")


def _py_settings_fallback_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for cls in parsed.nodes_of("class_definition"):
        if not _is_base_settings_class(cls, bindings) or (body := cls.child_by_field_name("body")) is None:
            continue
        yield from (
            finding for stmt in body.named_children if (finding := _settings_field_finding(parsed, stmt)) is not None
        )


def scan_python_defaults_and_errors(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    text = parsed.text
    if "getenv" in text or "environ" in text:
        yield from _py_env_fallback_findings(parsed, bindings)
    if "BaseSettings" in text:
        yield from _py_settings_fallback_findings(parsed, bindings)
    if (
        "HTTPException" in text
        or "format_exc" in text
        or ("except" in text and any(t in text for t in ("Response", "jsonify", "make_response")))
    ):
        yield from scan_python_http_errors(parsed, bindings)
