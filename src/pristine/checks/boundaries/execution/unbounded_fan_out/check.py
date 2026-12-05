import re
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.execution.unbounded_fan_out.fanned_collections import (
    loop_variables,
    unbounded_collection,
)
from pristine.checks.boundaries.execution.unbounded_fan_out.limiters import (
    SPAWN_METHODS,
    Limiters,
    holds_limiter,
    is_bounded_work,
    limiters_of,
)
from pristine.checks.boundaries.execution.unbounded_fan_out.scripts import script_fan_out
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of, calls_of
from pristine.syntax.nodes import COMPREHENSION_KINDS, NESTED_SCOPE_KINDS
from pristine.syntax.parsing import ParsedFile, line_of, node_text, typed_nodes
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors

CHECK_ID = "SAFE-8"
PYTHON_REQUIRED_TEXT = ("gather", "TaskGroup", "create_task_group")
SCRIPT_REQUIRED_TEXT = ("Promise", "all", "map", "async", "await")
TASK_GROUPS = frozenset({"asyncio.TaskGroup", "anyio.create_task_group"})
LOOP_KINDS = COMPREHENSION_KINDS | {"for_statement"}
DURABLE_WORKFLOW_PACKAGE = re.compile(r"(temporalio|mistralai\.workflows)(\.|$)")
FIX = "run it through an asyncio.Semaphore or a bounded pool, or iterate a collection with a named fixed bound"


def may_fan_out(parsed: ParsedFile) -> bool:
    if parsed.is_test:
        return False
    text = parsed.text
    if parsed.language == "python":
        return any(token in text for token in PYTHON_REQUIRED_TEXT)
    return parsed.language in SCRIPT_LANGUAGES and all(token in text for token in SCRIPT_REQUIRED_TEXT)


def is_fan_out(spread: Node) -> bool:
    if spread.type == "call":
        return callee_of(spread) == "map"
    if spread.type not in COMPREHENSION_KINDS or not spread.named_children:
        return False
    element = spread.named_children[0]
    return element.type == "call" and callee_of(element).split(".")[0] not in loop_variables(spread)


def gathered_loops(source: Node | ParsedFile, bindings: dict[str, str]) -> Iterator[tuple[Node, Node]]:
    for gather, callee, arguments in calls_of(source, "call"):
        if qualified_callee(callee, bindings) != "asyncio.gather":
            continue
        spreads = (arg.named_children[0] for arg in arguments if arg.type == "list_splat")
        yield from ((gather, spread) for spread in spreads if is_fan_out(spread))


def task_group_alias(item: Node, bindings: dict[str, str]) -> str | None:
    value = item.child_by_field_name("value")
    if value is None or value.type != "as_pattern":
        return None
    is_group = qualified_callee(callee_of(value.named_children[0]), bindings) in TASK_GROUPS
    return node_text(value.child_by_field_name("alias")) if is_group else None


def spawning_loop(call: Node, boundary: Node, parsed: ParsedFile) -> Node | None:
    for scope in ancestors(call):
        if scope == boundary or scope.type in NESTED_SCOPE_KINDS:
            return None
        if scope.type in LOOP_KINDS and unbounded_collection(scope, parsed) is not None:
            return scope
    return None


def spawns_in_task_group(statement: Node, alias: str, parsed: ParsedFile) -> Iterator[tuple[Node, Node]]:
    spawners = {f"{alias}.{method}" for method in SPAWN_METHODS}
    for spawn, callee, _ in calls_of(statement, "call"):
        if callee in spawners and (loop := spawning_loop(spawn, statement, parsed)) is not None:
            yield spawn, loop


def task_group_loops(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[tuple[Node, Node]]:
    for item in typed_nodes(parsed, "with_item"):
        alias = task_group_alias(item, bindings)
        statement = None if item.parent is None else item.parent.parent
        if alias is not None and statement is not None:
            yield from spawns_in_task_group(statement, alias, parsed)


def fanned_element(call: Node, loop: Node) -> Node | None:
    if loop.type == "call":
        arguments = loop.child_by_field_name("arguments")
        return arguments.named_children[0] if arguments and arguments.named_children else None
    return loop.named_children[0] if call != loop and loop.type != "for_statement" else call


def is_bounded(call: Node, loop: Node, limiters: Limiters) -> bool:
    body = loop.child_by_field_name("body") if loop.type == "for_statement" else None
    element = fanned_element(call, loop)
    return (body is not None and holds_limiter(body, limiters)) or (
        element is not None and is_bounded_work(element, limiters)
    )


def check_unbounded_fan_out(parsed: ParsedFile) -> list[Finding]:
    if parsed.language in SCRIPT_LANGUAGES:
        return script_fan_out(parsed)
    if parsed.language != "python" or parsed.is_test:
        return []
    bindings = import_bindings(parsed)
    if any(DURABLE_WORKFLOW_PACKAGE.match(module) for module in bindings.values()):
        return []
    has_gather = any(target in {"asyncio", "asyncio.gather"} for target in bindings.values())
    candidates = list(gathered_loops(parsed, bindings)) if has_gather else []
    candidates.extend(task_group_loops(parsed, bindings))
    if not candidates:
        return []
    limiters: Limiters | None = None
    findings: dict[int, Finding] = {}
    for call, loop in candidates:
        if (collection := unbounded_collection(loop, parsed)) is None:
            continue
        if limiters is None:
            limiters = limiters_of(parsed, bindings)
        if not is_bounded(call, loop, limiters):
            msg = f"'{callee_of(call)}' fans out over '{parsed.text_of(collection)}' with no concurrency bound; {FIX}"
            findings.setdefault(line_of(call), Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, msg))
    return sorted(findings.values(), key=lambda finding: finding.line)


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Unbounded Concurrent Fan-Out",
    summary=(
        "Python asyncio.gather over a spread comprehension or map, and TaskGroup spawns in a loop, that start "
        "work per item of an awaited load, where neither the fanned coroutine nor the loop body holds an "
        "asyncio or anyio semaphore or limiter with async with. A load is the awaited result of an imported "
        "function or of a method on another object than the method's own receiver, or a collection derived "
        "from one, and every assignment of the iterated name must be a load. Parameters, functions and methods "
        "of the same file, fields and items of a loaded record, slices, literals, loads that pass a size, "
        "tests, and durable workflow modules are exempt."
        " JS/TS Promise.all(items.map(async ...)) over a variable assigned only awaited imported loads, "
        "with awaited callback work. Parameters, local loads, sized loads, tests and durable workflows are exempt. "
        "Callbacks using an imported p-limit factory's limiter are exempt."
    ),
    run=requiring(may_fan_out, check_unbounded_fan_out),
)
