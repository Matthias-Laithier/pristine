from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of, node_text, returns_jsx, script_function_name

CHECK_ID = "SAFE-25"
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
BUILTIN_HOOKS = frozenset(
    {
        "useState",
        "useReducer",
        "useRef",
        "useMemo",
        "useCallback",
        "useContext",
        "useSyncExternalStore",
        "useTransition",
        "useDeferredValue",
        "useId",
        "useImperativeHandle",
        "useOptimistic",
        "useActionState",
        "useFormStatus",
        "useDebugValue",
        "useInsertionEffect",
        "useEffect",
        "useLayoutEffect",
    }
)
BRANCH_OR_LOOP_KINDS = frozenset(
    {
        "if_statement",
        "ternary_expression",
        "switch_statement",
        "for_statement",
        "for_in_statement",
        "while_statement",
        "do_statement",
        "catch_clause",
    }
)
SHORT_CIRCUIT_OPERATORS = frozenset({"&&", "||", "??"})
EARLY_EXIT_KINDS = frozenset({"return_statement", "throw_statement"})
HOOK_PREFIX_LENGTH = 3
REQUIRED_TEXT = dict.fromkeys(SCRIPT_LANGUAGES, ("use",))
HOOK_FIX = "call React hooks unconditionally at the top level of a component or custom hook before any early return"


def _is_hook_name(name: str) -> bool:
    if name in BUILTIN_HOOKS:
        return True
    return len(name) > HOOK_PREFIX_LENGTH and name.startswith("use") and name[HOOK_PREFIX_LENGTH].isupper()


def _is_component_or_hook(node: Node) -> bool:
    name = script_function_name(node)
    if name is not None and name:
        is_component = name[0].isupper() and any(ch.islower() for ch in name)
        return is_component or _is_hook_name(name)
    return node.parent is not None and node.parent.type == "export_statement" and returns_jsx(node)


def _hook_callee(call: Node) -> str | None:
    callee = callee_of(call)
    tail = callee.rsplit(".", 1)[-1]
    if tail in BUILTIN_HOOKS and (callee == tail or callee.startswith("React.")):
        return callee
    return callee if "." not in callee and _is_hook_name(callee) else None


def _child_entries(current: Node, statement: Node, *, in_nested: bool) -> list[tuple[Node, bool]]:
    if current != statement and current.type in FUNCTION_KINDS:
        return [] if _is_component_or_hook(current) else [(child, True) for child in reversed(current.named_children)]
    return [(child, in_nested) for child in reversed(current.named_children)]


def _owned_calls(statement: Node) -> Iterator[tuple[Node, bool]]:
    pending: list[tuple[Node, bool]] = [(statement, False)]
    while pending:
        current, in_nested = pending.pop()
        if current.type == "call_expression":
            yield current, in_nested
        pending.extend(_child_entries(current, statement, in_nested=in_nested))


def _is_short_circuit_rhs(holder: Node, call: Node) -> bool:
    if holder.type != "binary_expression":
        return False
    operator = node_text(holder.child_by_field_name("operator"))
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


def _is_inside_branch_or_loop(call: Node, root: Node) -> bool:
    holder = call.parent
    while holder is not None and holder != root:
        if (
            holder.type in BRANCH_OR_LOOP_KINDS and not _is_in_unconditional_head(holder, call)
        ) or _is_short_circuit_rhs(holder, call):
            return True
        holder = holder.parent
    return False


def _ancestors(node: Node, stop: Node) -> Iterator[Node]:
    holder = node.parent
    while holder is not None and holder != stop:
        yield holder
        holder = holder.parent


def _statement_exits(statement: Node) -> bool:
    if statement.type in EARLY_EXIT_KINDS:
        return True
    return any(
        node.type in EARLY_EXIT_KINDS
        for node in all_nodes(statement)
        if not any(parent.type in FUNCTION_KINDS for parent in _ancestors(node, statement))
    )


def _statement_hook_findings(parsed: ParsedFile, statement: Node, body: Node, *, saw_exit: bool) -> Iterator[Finding]:
    for call, in_nested in _owned_calls(statement):
        hook = _hook_callee(call)
        if hook is None:
            continue
        if in_nested:
            message = f"hook '{hook}' called inside a nested callback or helper; {HOOK_FIX}"
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message)
        elif _is_inside_branch_or_loop(call, body):
            message = f"hook '{hook}' called conditionally or in a loop; {HOOK_FIX}"
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message)
        elif saw_exit:
            message = f"hook '{hook}' called after an early return or throw; {HOOK_FIX}"
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message)


def _component_findings(parsed: ParsedFile, function: Node) -> Iterator[Finding]:
    body = function.child_by_field_name("body")
    if body is None or body.type != "statement_block":
        return
    saw_exit = False
    for statement in body.named_children:
        yield from _statement_hook_findings(parsed, statement, body, saw_exit=saw_exit)
        saw_exit = saw_exit or _statement_exits(statement)


def check_hooks_rules(parsed: ParsedFile) -> list[Finding]:
    if parsed.language not in SCRIPT_LANGUAGES or parsed.path.endswith(DECLARATION_SUFFIXES):
        return []
    findings: list[Finding] = []
    for node in parsed.nodes_of("function_declaration", "arrow_function", "function_expression"):
        if _is_component_or_hook(node):
            findings.extend(_component_findings(parsed, node))
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="React Rules of Hooks",
    summary=(
        "React hook calls inside conditionals, loops, catch clauses, logical/nullish short-circuits, nested "
        "callbacks, or after an early return/throw in a component (including memo/forwardRef/default export) "
        "or custom use* hook in JS/TS/JSX/TSX."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_hooks_rules),
)
