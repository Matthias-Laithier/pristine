from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.scattered_settings.python.annotations import py_first_non_comment
from pristine.checks.boundaries.data_flow.scattered_settings.python.bindings import is_in_pytest_hook
from pristine.checks.boundaries.data_flow.scattered_settings.python.expressions import (
    WRAPPER_CALLS,
    dotted_name,
    is_env_source_expr,
)
from pristine.checks.boundaries.data_flow.scattered_settings.python.imports import bindings_at
from pristine.checks.boundaries.data_flow.scattered_settings.python.scopes import EnvScopes, env_state_at
from pristine.checks.boundaries.data_flow.scattered_settings.rules import (
    is_command_runner_callee,
    is_settings_module_target,
    is_subprocess_callee,
)
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of
from pristine.syntax.python_calls import qualified_callee

INSPECTION_BUILTINS = frozenset(
    {
        "isinstance",
        "issubclass",
        "len",
        "bool",
        "sorted",
        "list",
        "set",
        "frozenset",
        "tuple",
        "iter",
        "type",
        "id",
        "repr",
        "str",
        "hash",
        "dir",
        "vars",
        "enumerate",
        "any",
        "all",
        "dict.fromkeys",
    }
)


def _is_exempt_forward(callee: str, qualified: str | None, shadowed: set[str]) -> bool:
    head = callee.split(".", 1)[0]
    if head not in shadowed and (
        callee in INSPECTION_BUILTINS or callee in WRAPPER_CALLS or qualified in WRAPPER_CALLS
    ):
        return True
    if callee.endswith(".update") and (qualified is None or qualified in {"os.environ.update", "os.environb.update"}):
        return True
    return is_subprocess_callee(callee, qualified) or is_settings_module_target(qualified, separator=".")


def _arg_value(arg: Node) -> Node | None:
    if arg.type == "keyword_argument":
        return arg.child_by_field_name("value")
    if arg.type == "dictionary_splat":
        return py_first_non_comment(arg)
    return arg


def _forwarded_arg_values(parsed: ParsedFile, call: Node, *, exempt_env_kw: bool) -> list[Node | None]:
    args = call.child_by_field_name("arguments")
    if args is None:
        return []
    return [
        _arg_value(arg)
        for arg in args.named_children
        if not (
            exempt_env_kw
            and arg.type == "keyword_argument"
            and parsed.text_of(arg.child_by_field_name("name")) == "env"
        )
    ]


def _passes_env_value(
    parsed: ParsedFile,
    arg_values: list[Node | None],
    bindings: dict[str, str],
    proven: set[str],
    shadowed: set[str],
    *,
    has_os: bool,
) -> bool:
    return any(
        is_env_source_expr(parsed, value, bindings, proven, has_os=has_os, shadowed=shadowed) for value in arg_values
    )


def forwarded_environ_lines(
    parsed: ParsedFile,
    module_bindings: dict[str, str],
    local_bindings: dict[int, dict[str, str]],
    scopes: EnvScopes,
    *,
    has_os: bool,
) -> Iterator[int]:
    for call in parsed.nodes_of("call"):
        if is_in_pytest_hook(call):
            continue
        callee = dotted_name(call.child_by_field_name("function")) or callee_of(call)
        bindings = bindings_at(call, module_bindings, local_bindings)
        _, proven, shadowed = env_state_at(parsed, call, scopes)
        qualified = None if callee.split(".", 1)[0] in shadowed else qualified_callee(callee, bindings)
        if _is_exempt_forward(callee, qualified, shadowed):
            continue
        arg_values = _forwarded_arg_values(parsed, call, exempt_env_kw=is_command_runner_callee(callee))
        if _passes_env_value(parsed, arg_values, bindings, proven, shadowed, has_os=has_os):
            yield line_of(call)
