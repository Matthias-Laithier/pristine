import re
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.clients.script_calls import ScriptScopes, script_bindings, script_scopes
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import NESTED_SCOPE_KINDS
from pristine.syntax.parsing import ParsedFile, is_async, line_of, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors, own_nodes

CHECK_ID = "SAFE-5"
SCRIPT_ASYNC_PREFIXES = (
    "axios",
    "node-fetch",
    "undici",
    "fs/promises",
    "node:fs/promises",
    "timers/promises",
    "node:timers/promises",
)
TASK_FACTORIES = frozenset({"asyncio.create_task", "asyncio.ensure_future"})
LOOP_RECEIVER = re.compile(r"([\w.]*\.)?\w*loop(\(\))?", re.IGNORECASE)
CANCELLED_ERRORS = frozenset({"asyncio.CancelledError", "asyncio.exceptions.CancelledError"})
HTTP_METHODS = frozenset({"get", "post", "put", "patch", "delete", "head", "options", "request"})
FS_METHODS = frozenset(
    {"readFile", "writeFile", "appendFile", "readdir", "stat", "lstat", "access"}
    | {"unlink", "mkdir", "rm", "rename", "copyFile", "open"}
)
ASYNC_TARGETS = (
    frozenset({"node-fetch/default", "undici/fetch"})
    | {f"{m}/{fn}" for m in ("fs/promises", "node:fs/promises") for fn in FS_METHODS}
    | {f"{m}/{fn}" for m in ("timers/promises", "node:timers/promises") for fn in ("setTimeout", "setImmediate")}
)


def dropped_tasks(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for call in parsed.nodes_of("call"):
        parent = call.parent
        if parent is None or parent.type not in {"module", "block"}:
            continue
        callee = callee_of(call)
        receiver, _, method = callee.rpartition(".")
        is_spawn = (method == "create_task" and LOOP_RECEIVER.fullmatch(receiver) is not None) or (
            qualified_callee(callee, bindings) in TASK_FACTORIES
        )
        if is_spawn:
            msg = f"'{callee}(...)' creates a task and drops its reference; keep the task and await it, or spawn it in a TaskGroup"
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, msg)


def caught_names(clause: Node) -> list[str]:
    caught = clause.child_by_field_name("value")
    if caught is not None and caught.type == "as_pattern":
        caught = caught.named_children[0]
    if caught is None:
        return []
    nodes = caught.named_children if caught.type in {"tuple", "parenthesized_expression"} else [caught]
    return [node_text(item) or "" for item in nodes]


def can_be_cancelled(clause: Node) -> bool:
    chain: list[Node] = []
    for scope in ancestors(clause):
        chain.append(scope)
        if scope.type in NESTED_SCOPE_KINDS:
            break
    if not chain or not is_async(chain[-1]) or any(n.type in {"except_clause", "finally_clause"} for n in chain):
        return False
    body = chain[0].child_by_field_name("body")
    if body is None:
        return False
    return any(
        n.type not in NESTED_SCOPE_KINDS
        and (
            is_async(n)
            or (n.type == "await" and n.named_children[0].type not in {"identifier", "attribute", "subscript"})
        )
        for n in own_nodes(body)
    )


def catches_cancellation(clause: Node, bindings: dict[str, str]) -> bool:
    names = caught_names(clause)
    if any(qualified_callee(name, bindings) in CANCELLED_ERRORS for name in names):
        return can_be_cancelled(clause)
    if (names and "BaseException" not in names) or not can_be_cancelled(clause):
        return False
    siblings = parent.named_children if (parent := clause.parent) is not None else [clause]
    return not any(
        qualified_callee(name, bindings) in CANCELLED_ERRORS
        for node in siblings[: siblings.index(clause)]
        for name in caught_names(node)
    )


def uses_caught_value(ref: Node) -> bool:
    parent = ref.parent
    holder = None if parent is None else parent.parent
    if parent is None or holder is None or parent.type == "interpolation":
        return False
    if parent.type == "keyword_argument":
        return (
            ref == parent.child_by_field_name("value") and node_text(parent.child_by_field_name("name")) != "exc_info"
        )
    return parent.type != "argument_list" or callee_of(holder) not in {"str", "repr", "type"}


def propagates(clause: Node) -> bool:
    caught = clause.child_by_field_name("value")
    alias = None if caught is None else node_text(caught.child_by_field_name("alias"))
    nodes = [n for n in own_nodes(clause.named_children[-1]) if n.type not in NESTED_SCOPE_KINDS]
    return any(n.type == "raise_statement" for n in nodes) or any(
        uses_caught_value(n) for n in nodes if n.type == "identifier" and node_text(n) in {alias, "add_note"}
    )


def swallowed_cancellations(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for clause in parsed.nodes_of("except_clause"):
        if catches_cancellation(clause, bindings) and not propagates(clause):
            caught = clause.child_by_field_name("value")
            head = "except" if caught is None else f"except {' '.join((parsed.text_of(caught) or '').split())}"
            msg = f"'{head}' swallows the task's cancellation; re-raise it with a bare 'raise' after the cleanup"
            yield Finding(parsed.path, line_of(clause), CHECK_ID, Severity.ERROR, msg)


def is_known_operation(call: Node, bindings: dict[str, str], scopes: ScriptScopes) -> bool:
    callee = node_text(call.child_by_field_name("function")) or ""
    head, _, tail = callee.partition(".")
    if (binding := bindings.get(head)) is None:
        return False
    target = binding + ("/" + tail.replace(".", "/") if tail else "")
    normalized = target.replace("/default/", "/")
    return (
        normalized in ASYNC_TARGETS
        or target == "axios/default"
        or (normalized.startswith("axios/") and normalized.removeprefix("axios/") in HTTP_METHODS)
    ) and not scopes.is_shadowed(call, head, include_imports=False)


def dropped_operations(parsed: ParsedFile) -> list[Finding]:
    bindings = {
        name: target for name, target in script_bindings(parsed).items() if target.startswith(SCRIPT_ASYNC_PREFIXES)
    }
    scopes = script_scopes(parsed)
    return [
        Finding(
            parsed.path,
            line_of(call),
            CHECK_ID,
            Severity.ERROR,
            f"'{callee_of(call)}(...)' drops a known asynchronous operation; await, return, or retain and handle its promise",
        )
        for statement in (parsed.nodes_of("expression_statement") if bindings else ())
        for call in statement.named_children
        if call.type == "call_expression" and is_known_operation(call, bindings, scopes)
    ]


def may_drop_task(parsed: ParsedFile) -> bool:
    text = parsed.text
    if parsed.language == "python":
        return "create_task" in text or "ensure_future" in text or ("async" in text and "except" in text)
    candidate = "axios" in text or "node-fetch" in text or "undici" in text or "promises" in text
    return parsed.language in SCRIPT_LANGUAGES and "import_statement" in parsed.nodes_by_type and candidate


def check_task_ownership(parsed: ParsedFile) -> list[Finding]:
    if parsed.language in SCRIPT_LANGUAGES:
        return dropped_operations(parsed)
    if parsed.language != "python":
        return []
    bindings = import_bindings(parsed)
    findings: list[Finding] = []
    if "create_task" in parsed.text or "ensure_future" in parsed.text:
        findings.extend(dropped_tasks(parsed, bindings))
    if "async" in parsed.text and "except" in parsed.text and "except_clause" in parsed.nodes_by_type:
        findings.extend(swallowed_cancellations(parsed, bindings))
    return sorted(findings, key=lambda finding: finding.line)


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Dropped Tasks and Cancellation",
    summary=(
        "Python asyncio tasks created and dropped as a bare statement, and except clauses that catch "
        "CancelledError, or BaseException in an async def, without re-raising it."
        " JS/TS bare calls to imported axios, node-fetch/undici fetch, and Node fs/timers promise APIs; "
        "assigned, returned, awaited and explicitly handled promises are exempt. Generic floating promises "
        "and cancellation equivalence are not inferred."
    ),
    run=requiring(may_drop_task, check_task_ownership),
)
