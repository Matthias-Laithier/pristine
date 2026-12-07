import re
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.injection.python.values import FlowCache, flow_cache, is_trusted
from pristine.syntax.parsing import ParsedFile
from pristine.syntax.python_calls import keyword_values, positional_arguments, qualified_callee
from pristine.syntax.python_strings import STRING_KINDS, built_string

EVAL_LENGTH = 4
SQL_START = re.compile(r"\s*(SELECT|INSERT|UPDATE|DELETE|WITH|CREATE|DROP|ALTER)\b", re.IGNORECASE)
SQL_FUNCTIONS = frozenset(
    {
        "execute",
        "executemany",
        "executescript",
        "fetch",
        "fetchrow",
        "fetchval",
        "fetch_all",
        "fetch_one",
        "text",
        "raw",
    }
)
SQL_SUFFIXES, SQL_TEXT_MARKERS = tuple(SQL_FUNCTIONS), ("execute", "fetch", "text", "raw")
SQL_FIX = "pass values as bound parameters, and map identifiers through a fixed literal mapping"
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


def is_built_sql(parsed: ParsedFile, node: Node) -> bool:
    built = built_string(node)
    if built is None or built.template.type not in STRING_KINDS:
        return False
    tmpl = built.template
    head = tmpl.named_children[0] if tmpl.type == "concatenated_string" and tmpl.named_children else tmpl
    parts = head.named_children if head.type == "string" else []
    lead = parsed.text_of(parts[1]) or "" if len(parts) > 1 and parts[1].type == "string_content" else ""
    if SQL_START.match(lead) is None:
        return False
    return not all(is_trusted(value, flow_cache(parsed)) for value in built.values)


def _arg_call(node: Node) -> Node | None:
    call = node.parent.parent if node.parent is not None and node.parent.type == "argument_list" else None
    return call if call is not None and call.type == "call" else None


def _format_call_of(node: Node) -> Node | None:
    p = node.parent.parent if node.parent is not None and node.parent.type == "concatenated_string" else node.parent
    fmt = None if p is None or p.type != "attribute" else p.parent
    return None if fmt is None or fmt.type != "call" else _arg_call(fmt)


def _sql_candidate_calls(parsed: ParsedFile, *, has_format: bool) -> list[Node]:
    by_type, seen = parsed.nodes_by_type, dict[int, Node]()
    for node in by_type.get("interpolation", ()):
        if (p := node.parent) is None or p.type != "string":
            continue
        arg = p.parent if p.parent is not None and p.parent.type == "concatenated_string" else p
        if (call := _arg_call(arg)) is not None:
            seen[call.start_byte] = call
    for node in by_type.get("binary_operator", ()):
        if (call := _arg_call(node)) is not None:
            seen[call.start_byte] = call
    if has_format:
        seen.update({c.start_byte: c for n in by_type.get("string", ()) if (c := _format_call_of(n)) is not None})
    return [seen[pos] for pos in sorted(seen)] if len(seen) > 1 else list(seen.values())


def scan_sql(parsed: ParsedFile) -> Iterator[tuple[Node, str]]:
    by_type, text = parsed.nodes_by_type, parsed.text
    if "string" not in by_type or not any(marker in text for marker in SQL_TEXT_MARKERS):
        return
    has_format = ".format" in text
    if "interpolation" not in by_type and "binary_operator" not in by_type and not has_format:
        return
    is_ascii, endswith, text_of = parsed.is_ascii, text.endswith, parsed.text_of
    for node in _sql_candidate_calls(parsed, has_format=has_format):
        fn = node.named_child(0)
        if fn is None or (is_ascii and not endswith(SQL_SUFFIXES, fn.start_byte, fn.end_byte)):
            continue
        tail = fn.child_by_field_name("attribute") if fn.type == "attribute" else fn
        if text_of(tail) not in SQL_FUNCTIONS:
            continue
        raw = text_of(fn) or ""
        callee = "".join(raw.split()) if (" " in raw or "\n" in raw or "\t" in raw or "\r" in raw) else raw
        args = node.child_by_field_name("arguments")
        pos = [] if args is None else positional_arguments(args.named_children)
        if callee.rsplit(".", 1)[-1] in SQL_FUNCTIONS and pos and is_built_sql(parsed, pos[0]):
            yield node, f"'{callee}' receives SQL built from non-literal values; {SQL_FIX}"


def call_injection(
    parsed: ParsedFile, callee: str, qualified: str, arguments: list[Node], cache: FlowCache
) -> str | None:
    sub_shell = keyword_values(arguments).get("shell") if qualified.startswith("subprocess.") else None
    shell = qualified in SHELL_FUNCTIONS or (sub_shell is not None and parsed.text_of(sub_shell) == "True")
    evaluates = callee in EVALUATING_BUILTINS and not qualified
    command = next(iter(positional_arguments(arguments)), None) if shell or evaluates else None
    is_dynamic = command is not None and not is_trusted(command, cache)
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
        if n is not None
    ]
    targets.extend(stmt.child_by_field_name("module_name") for stmt in by_type.get("import_from_statement", ()))
    heads = {
        (text_of(t) or "").partition(".")[0]
        for t in targets
        if t is not None and (not is_ascii or text[t.start_byte] in EXEC_FIRST_CHARS)
    }
    return {h for h in heads if (toks := EXEC_MODULE_TOKENS.get(h)) is not None and any(tok in text for tok in toks)}


def _eval_callee(parsed: ParsedFile, node: Node) -> str | None:
    if parsed.is_ascii:
        start = node.start_byte
        if parsed.text[start : start + EVAL_LENGTH] not in EVALUATING_BUILTINS:
            return None
        fn = node.named_child(0)
        ok = fn is not None and fn.type == "identifier" and fn.end_byte - fn.start_byte == EVAL_LENGTH
        return parsed.text[start : start + EVAL_LENGTH] if ok else None
    fn = node.named_child(0)
    callee = parsed.text_of(fn) or "" if fn is not None and fn.type == "identifier" else ""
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
        if (is_ascii and text[node.start_byte] not in first_chars) or (fn := node.named_child(0)) is None:
            continue
        raw = parsed.text_of(fn) or ""
        callee = "".join(raw.split()) if (" " in raw or "\n" in raw or "\t" in raw or "\r" in raw) else raw
        qualified = qualified_callee(callee, bindings) or ""
        if not qualified and (callee not in EVALUATING_BUILTINS or callee in cache.bindings):
            continue
        args = node.child_by_field_name("arguments")
        msg = None if args is None else call_injection(parsed, callee, qualified, args.named_children, cache)
        if msg is not None:
            yield node, msg
