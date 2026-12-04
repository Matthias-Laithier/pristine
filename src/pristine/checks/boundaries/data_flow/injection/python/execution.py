import re
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.injection.python.values import FlowCache, flow_cache, is_trusted
from pristine.syntax.parsing import ParsedFile, node_text
from pristine.syntax.python_calls import keyword_values, positional_arguments, qualified_callee
from pristine.syntax.python_strings import STRING_KINDS, built_string

SQL_START = re.compile(r"\s*(SELECT|INSERT|UPDATE|DELETE|WITH|CREATE|DROP|ALTER)\b", re.IGNORECASE)
SQL_FUNCTIONS = frozenset(
    {"execute", "executemany", "executescript", "fetch", "fetchrow", "fetchval", "fetch_all", "fetch_one"}
    | {"text", "raw"}
)
SQL_FIX = "pass values as bound parameters, and map identifiers through a fixed literal mapping"
SHELL_FUNCTIONS = frozenset(
    ["os.system", "os.popen", "subprocess.getoutput", "subprocess.getstatusoutput", "asyncio.create_subprocess_shell"]
)
EVALUATING_BUILTINS = frozenset({"eval", "exec"})
UNSAFE_DESERIALIZERS = frozenset(["pickle.load", "pickle.loads", "yaml.unsafe_load", "yaml.unsafe_load_all"])
LOADER_DESERIALIZERS = frozenset({"yaml.load", "yaml.load_all"})
UNSAFE_LOADERS = frozenset(["Loader", "FullLoader", "UnsafeLoader", "CLoader", "CFullLoader", "CUnsafeLoader"])
SHELL_FIX = "pass an argument list without a shell"
EVAL_FIX = "parse the value into data, such as with ast.literal_eval or json.loads"
DESERIALIZER_FIX = "load a data format such as JSON, or yaml.safe_load"


def leading_text(node: Node) -> str:
    head = node.named_children[0] if node.type == "concatenated_string" and node.named_children else node
    parts = head.named_children if head.type == "string" else []
    return node_text(parts[1]) or "" if len(parts) > 1 and parts[1].type == "string_content" else ""


def is_built_sql(parsed: ParsedFile, node: Node) -> bool:
    built = built_string(node)
    if (
        built is None
        or built.template.type not in STRING_KINDS
        or SQL_START.match(leading_text(built.template)) is None
    ):
        return False
    cache = flow_cache(parsed)
    return not all(is_trusted(value, cache) for value in built.values)


def scan_sql(parsed: ParsedFile, calls: list[tuple[Node, str, list[Node]]]) -> Iterator[tuple[Node, str]]:
    for node, callee, arguments in calls:
        positional = positional_arguments(arguments)
        if positional and callee.rsplit(".", 1)[-1] in SQL_FUNCTIONS and is_built_sql(parsed, positional[0]):
            yield node, f"'{callee}' receives SQL built from non-literal values; {SQL_FIX}"


def runs_shell(qualified: str, arguments: list[Node]) -> bool:
    if qualified in SHELL_FUNCTIONS:
        return True
    if not qualified.startswith("subprocess."):
        return False
    shell = keyword_values(arguments).get("shell")
    return shell is not None and node_text(shell) == "True"


def has_unsafe_loader(arguments: list[Node]) -> bool:
    positional = positional_arguments(arguments)
    loader = keyword_values(arguments).get("Loader") or (positional[1] if len(positional) > 1 else None)
    return loader is None or (node_text(loader) or "").rsplit(".", 1)[-1] in UNSAFE_LOADERS


def call_injection(callee: str, qualified: str, arguments: list[Node], cache: FlowCache) -> str | None:
    shell = runs_shell(qualified, arguments)
    evaluates = callee in EVALUATING_BUILTINS and not qualified
    command = next(iter(positional_arguments(arguments)), None) if shell or evaluates else None
    is_dynamic = command is not None and not is_trusted(command, cache)
    if is_dynamic and shell:
        return f"'{callee}' runs a shell command built from non-literal values; {SHELL_FIX}"
    if is_dynamic and evaluates:
        return f"'{callee}' evaluates a non-literal value as code; {EVAL_FIX}"
    if qualified in UNSAFE_DESERIALIZERS or (qualified in LOADER_DESERIALIZERS and has_unsafe_loader(arguments)):
        return f"'{callee}' can construct arbitrary objects from its input; {DESERIALIZER_FIX}"
    return None


def scan_execution(parsed: ParsedFile, calls: list[tuple[Node, str, list[Node]]]) -> Iterator[tuple[Node, str]]:
    cache = flow_cache(parsed)
    for node, callee, arguments in calls:
        if (
            message := call_injection(callee, qualified_callee(callee, cache.bindings) or "", arguments, cache)
        ) is not None:
            yield node, message
