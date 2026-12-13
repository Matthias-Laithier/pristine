from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.injection.python.flow import FlowCache, flow_cache
from pristine.checks.boundaries.data_flow.injection.python.values import is_trusted
from pristine.syntax.parsing import ParsedFile
from pristine.syntax.python_calls import keyword_values, positional_arguments, qualified_callee

EVAL_LENGTH = 4
SHELL_FUNCTIONS = frozenset(
    ["os.system", "os.popen", "subprocess.getoutput", "subprocess.getstatusoutput", "asyncio.create_subprocess_shell"]
)
EVALUATING_BUILTINS = frozenset({"eval", "exec"})
UNSAFE_DESERIALIZERS = frozenset(["pickle.load", "pickle.loads", "yaml.unsafe_load", "yaml.unsafe_load_all"])
LOADER_DESERIALIZERS = frozenset({"yaml.load", "yaml.load_all"})
UNSAFE_LOADERS = frozenset(["Loader", "FullLoader", "UnsafeLoader", "CLoader", "CFullLoader", "CUnsafeLoader"])
EXEC_MODULE_TOKENS: dict[str, tuple[str, ...]] = {
    "os": ("system", "popen"),
    "subprocess": ("shell", "output"),
    "asyncio": ("create_subprocess_shell",),
    "pickle": ("load",),
    "yaml": ("load",),
}
EXEC_FIRST_CHARS = frozenset("osapy")
SHELL_FIX = "pass an argument list without a shell"
EVAL_FIX = "parse the value into data, such as with ast.literal_eval or json.loads"
DESERIALIZER_FIX = "load a data format such as JSON, or yaml.safe_load"


def call_injection(
    parsed: ParsedFile, callee: str, qualified: str, arguments: list[Node], cache: FlowCache
) -> str | None:
    sub_shell = keyword_values(arguments).get("shell") if qualified.startswith("subprocess.") else None
    shell = qualified in SHELL_FUNCTIONS or (sub_shell is not None and parsed.text_of(sub_shell) == "True")
    evaluates = callee in EVALUATING_BUILTINS and not qualified
    command = next(iter(positional_arguments(arguments)), None) if shell or evaluates else None
    ctx = "shell" if shell else "eval"
    is_dynamic = command is not None and not is_trusted(command, cache, context=ctx)
    if is_dynamic and shell:
        return f"'{callee}' runs a shell command built from non-literal values; {SHELL_FIX}"
    if is_dynamic and evaluates:
        return f"'{callee}' evaluates a non-literal value as code; {EVAL_FIX}"
    if qualified in UNSAFE_DESERIALIZERS:
        return f"'{callee}' can construct arbitrary objects from its input; {DESERIALIZER_FIX}"
    if qualified in LOADER_DESERIALIZERS:
        pos = positional_arguments(arguments)
        loader = keyword_values(arguments).get("Loader") or (pos[1] if len(pos) > 1 else None)
        if loader is None or (parsed.text_of(loader) or "").rsplit(".", 1)[-1] in UNSAFE_LOADERS:
            return f"'{callee}' can construct arbitrary objects from its input; {DESERIALIZER_FIX}"
    return None


def _active_exec_modules(parsed: ParsedFile) -> set[str]:
    by_type, text, is_ascii, text_of = parsed.nodes_by_type, parsed.text, parsed.is_ascii, parsed.text_of
    targets = [
        n.child_by_field_name("name") if n.type == "aliased_import" else n
        for stmt in by_type.get("import_statement", ())
        for n in ((stmt.named_child(0),) if stmt.named_child_count == 1 else stmt.children_by_field_name("name"))
    ]
    targets.extend(stmt.child_by_field_name("module_name") for stmt in by_type.get("import_from_statement", ()))
    heads = {
        (text_of(t) or "").partition(".")[0]
        for t in targets
        if t is not None and (not is_ascii or text[t.start_byte] in EXEC_FIRST_CHARS)
    }
    return {h for h in heads if (toks := EXEC_MODULE_TOKENS.get(h)) is not None and any(tok in text for tok in toks)}


def _eval_callee(parsed: ParsedFile, node: Node) -> str | None:
    if not node.named_child_count:
        return None
    if parsed.is_ascii:
        start = node.start_byte
        if parsed.text[start : start + EVAL_LENGTH] not in EVALUATING_BUILTINS:
            return None
        fn = node.named_child(0)
        ok = fn.type == "identifier" and fn.end_byte - fn.start_byte == EVAL_LENGTH
        return parsed.text[start : start + EVAL_LENGTH] if ok else None
    fn = node.named_child(0)
    callee = parsed.text_of(fn) or "" if fn.type == "identifier" else ""
    return callee if callee in EVALUATING_BUILTINS else None


def _scan_eval_only(parsed: ParsedFile, calls: list[Node]) -> Iterator[tuple[Node, str]]:
    text, is_ascii = parsed.text, parsed.is_ascii
    if not is_ascii and "eval" not in text and "exec" not in text:
        return
    cache: FlowCache | None = None
    for node in calls:
        if (is_ascii and text[node.start_byte] != "e") or (callee := _eval_callee(parsed, node)) is None:
            continue
        cache = cache or flow_cache(parsed)
        if callee in cache.bindings or (args := node.child_by_field_name("arguments")) is None:
            continue
        if (msg := call_injection(parsed, callee, "", args.named_children, cache)) is not None:
            yield node, msg


def scan_execution(parsed: ParsedFile) -> Iterator[tuple[Node, str]]:
    if (calls := parsed.nodes_by_type.get("call")) is None:
        return
    active_mods = _active_exec_modules(parsed)
    cache = flow_cache(parsed) if active_mods else None
    bindings = {k: v for k, v in cache.bindings.items() if v.partition(".")[0] in active_mods} if cache else {}
    if not bindings or cache is None:
        yield from _scan_eval_only(parsed, calls)
        return
    text, is_ascii, first_chars = parsed.text, parsed.is_ascii, {k[0] for k in bindings if k} | {"e"}
    for node in calls:
        if (is_ascii and text[node.start_byte] not in first_chars) or not node.named_child_count:
            continue
        fn = node.named_child(0)
        raw = parsed.text_of(fn) or ""
        callee = "".join(raw.split()) if (" " in raw or "\n" in raw or "\t" in raw or "\r" in raw) else raw
        qualified = qualified_callee(callee, bindings) or ""
        if not qualified and (callee not in EVALUATING_BUILTINS or callee in cache.bindings):
            continue
        args = node.child_by_field_name("arguments")
        msg = None if args is None else call_injection(parsed, callee, qualified, args.named_children, cache)
        if msg is not None:
            yield node, msg
