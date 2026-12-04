from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "SAFE-25"
BUILTIN_HOOKS = frozenset(
    {"useState", "useReducer", "useRef", "useMemo", "useCallback", "useContext", "useSyncExternalStore"}
    | {"useTransition", "useDeferredValue", "useId", "useImperativeHandle", "useOptimistic", "useActionState"}
    | {"useFormStatus", "useDebugValue", "useInsertionEffect", "useEffect", "useLayoutEffect"}
)
BRANCH_OR_LOOP_KINDS = frozenset(
    {"if_statement", "ternary_expression", "switch_statement", "for_statement", "for_in_statement"}
    | {"while_statement", "do_statement", "catch_clause"}
)
SHORT_CIRCUIT_OPERATORS = frozenset({"&&", "||", "??"})
HOOK_FIX = "call React hooks unconditionally at the top level of a component or custom hook before any early return"


def _hook_callee(parsed: ParsedFile, call: Node) -> str | None:
    callee = jn.callee_text(parsed, call)
    if "." not in callee:
        return callee if jn.is_hook_name(callee) else None
    tail = callee.rsplit(".", 1)[-1]
    return callee if tail in BUILTIN_HOOKS and callee.startswith("React.") else None


def _is_short_circuit_rhs(parsed: ParsedFile, holder: Node, call: Node) -> bool:
    if holder.type != "binary_expression":
        return False
    operator = parsed.text_of(holder.child_by_field_name("operator"))
    right = holder.child_by_field_name("right")
    return operator in SHORT_CIRCUIT_OPERATORS and right is not None and call.start_byte >= right.start_byte


def _is_in_unconditional_head(holder: Node, call: Node) -> bool:
    head = (
        holder.child_by_field_name("condition")
        if holder.type in {"ternary_expression", "if_statement"}
        else holder.child_by_field_name("value")
        if holder.type == "switch_statement"
        else None
    )
    return head is not None and head.start_byte <= call.start_byte and call.end_byte <= head.end_byte


def _exit_children(node: Node, *, in_caught_try: bool) -> list[tuple[Node, bool]]:
    if node.type != "try_statement":
        return [(child, in_caught_try) for child in reversed(node.named_children)]
    has_catch = node.child_by_field_name("handler") is not None
    try_body = node.child_by_field_name("body")
    return [(child, in_caught_try or (has_catch and child == try_body)) for child in reversed(node.named_children)]


def _statement_exits(statement: Node) -> bool:
    pending: list[tuple[Node, bool]] = [(statement, False)]
    while pending:
        current, in_caught_try = pending.pop()
        if current.type in FUNCTION_KINDS:
            continue
        if current.type == "return_statement" or (current.type == "throw_statement" and not in_caught_try):
            return True
        if current.named_child_count:
            pending.extend(_exit_children(current, in_caught_try=in_caught_try))
    return False


def _is_after_exit(fn: Node, body: Node, call: Node, exit_cache: dict[int, tuple[int, int | None]]) -> bool:
    if body.type != "statement_block":
        return False
    checked, exit_byte = exit_cache.get(fn.id, (0, None))
    if exit_byte is not None:
        return call.start_byte > exit_byte
    stmts = body.named_children
    for idx in range(checked, len(stmts)):
        stmt = stmts[idx]
        if stmt.end_byte >= call.start_byte:
            exit_cache[fn.id] = (idx, None)
            return False
        if _statement_exits(stmt):
            exit_cache[fn.id] = (idx + 1, stmt.end_byte)
            return True
    exit_cache[fn.id] = (len(stmts), None)
    return False


def _is_component_or_hook(parsed: ParsedFile, node: Node, role_cache: dict[int, bool]) -> bool:
    if node.id not in role_cache:
        label, _, _ = jn.scope_role(parsed, node, require_jsx_for_named=False)
        role_cache[node.id] = label is not None
    return role_cache[node.id]


def _hook_finding(
    parsed: ParsedFile,
    call: Node,
    hook: str,
    owner: Node,
    body: Node,
    exit_cache: dict[int, tuple[int, int | None]],
    *,
    in_nested: bool,
    in_branch: bool,
) -> Finding | None:
    if owner.child_by_field_name("body") != body:
        return None
    if in_nested:
        reason = "inside a nested callback or helper"
    elif in_branch:
        reason = "conditionally or in a loop"
    elif _is_after_exit(owner, body, call, exit_cache):
        reason = "after an early return or throw"
    else:
        return None
    return Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, f"hook '{hook}' called {reason}; {HOOK_FIX}")


def _is_branch_holder(parsed: ParsedFile, holder: Node, call: Node) -> bool:
    return (holder.type in BRANCH_OR_LOOP_KINDS and not _is_in_unconditional_head(holder, call)) or (
        _is_short_circuit_rhs(parsed, holder, call)
    )


def _classify_hook_call(
    parsed: ParsedFile,
    call: Node,
    hook: str,
    role_cache: dict[int, bool],
    exit_cache: dict[int, tuple[int, int | None]],
) -> Finding | None:
    in_nested, in_branch = False, False
    prev, holder = call, call.parent
    while holder is not None:
        if holder.type in jn.SCRIPT_FN_KINDS and _is_component_or_hook(parsed, holder, role_cache):
            return _hook_finding(parsed, call, hook, holder, prev, exit_cache, in_nested=in_nested, in_branch=in_branch)
        if holder.type in FUNCTION_KINDS:
            in_nested = True
        elif not in_nested and _is_branch_holder(parsed, holder, call):
            in_branch = True
        prev, holder = holder, holder.parent
    return None


def _hook_findings(parsed: ParsedFile) -> Iterator[Finding]:
    role_cache: dict[int, bool] = {}
    exit_cache: dict[int, tuple[int, int | None]] = {}
    for call in parsed.nodes_of("call_expression"):
        if (hook := _hook_callee(parsed, call)) is None:
            continue
        if (finding := _classify_hook_call(parsed, call, hook, role_cache, exit_cache)) is not None:
            yield finding


def check_hooks_rules(parsed: ParsedFile) -> list[Finding]:
    if not jn.is_eligible(parsed, jn.SCRIPT_LANGUAGES_SET) or not jn.has_hook_token(parsed):
        return []
    return list(_hook_findings(parsed))


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="React Rules of Hooks",
    summary=(
        "React hook calls inside conditionals, loops, catch clauses, logical/nullish short-circuits, nested "
        "callbacks, or after an early return/throw in a component (including memo/forwardRef/default export) "
        "or custom use* hook in JS/TS/JSX/TSX."
    ),
    run=check_hooks_rules,
)
