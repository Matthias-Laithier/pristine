lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import heads, mentions_any, requiring
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import BoundedCall, calls_of
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of, node_text
from pristine.syntax.python_calls import has_bound, import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors

CHECK_ID = "SAFE-15"
NOW_FIX = "use datetime.now(UTC)"
TIMESTAMP_FIX = "use datetime.fromtimestamp(timestamp, UTC)"
LOCAL_RESULT_USES = frozenset(
    {"astimezone", "date", "timestamp", "strftime", "year", "month", "day", "weekday", "isoweekday", "hour", "minute"}
)
SCOPE_KINDS = frozenset({"function_definition", "module"})
PASS_THROUGH_KINDS = frozenset({"parenthesized_expression", "binary_operator"})
LOCAL_TIME_CALLS = frozenset({"datetime.datetime.now", "datetime.datetime.today", "datetime.datetime.fromtimestamp"})
NAIVE_CALLS = {
    "datetime.datetime.now": BoundedCall("tz", 0, Severity.ERROR, NOW_FIX),
    "datetime.datetime.today": BoundedCall("tz", None, Severity.ERROR, NOW_FIX),
    "datetime.datetime.utcnow": BoundedCall("tz", None, Severity.ERROR, NOW_FIX),
    "datetime.datetime.fromtimestamp": BoundedCall("tz", 1, Severity.ERROR, TIMESTAMP_FIX),
    "datetime.datetime.utcfromtimestamp": BoundedCall("tz", None, Severity.ERROR, TIMESTAMP_FIX),
}


def attribute_use(value: Node) -> str | None:
    holder = value.parent
    while holder is not None and holder.type in PASS_THROUGH_KINDS:
        holder = holder.parent
    return None if holder is None else node_text(holder.child_by_field_name("attribute"))


def is_local_time_use(call: Node, qualified: str) -> bool:
    if qualified not in LOCAL_TIME_CALLS:
        return False
    assignment = call.parent
    target = (
        assignment.child_by_field_name("left") if assignment is not None and assignment.type == "assignment" else None
    )
    if target is None or target.type != "identifier":
        return attribute_use(call) in LOCAL_RESULT_USES
    scope = next((ancestor for ancestor in ancestors(call) if ancestor.type in SCOPE_KINDS), call)
    uses = [
        attribute_use(node)
        for node in all_nodes(scope)
        if node.type == "identifier"
        and node != target
        and node.text == target.text
        and not (node.parent is not None and node.parent.child_by_field_name("attribute") == node)
    ]
    return all(use in LOCAL_RESULT_USES for use in (uses or [attribute_use(call)]))


def check_naive_datetimes(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python":
        return []
    bindings = import_bindings(parsed)
    return [
        Finding(
            parsed.path,
            line_of(node),
            CHECK_ID,
            call.severity,
            f"'{callee}()' creates a naive datetime for an instant; {call.fix}",
        )
        for node, callee, arguments in calls_of(parsed, "call")
        if (call := NAIVE_CALLS.get(qualified := qualified_callee(callee, bindings) or "")) is not None
        and not has_bound(arguments, call)
        and not is_local_time_use(node, qualified)
    ]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Naive Datetimes",
    summary=(
        "Python naive datetimes for instants: datetime.utcnow, utcfromtimestamp, today, and now or "
        "fromtimestamp without a timezone. date.today is allowed. "
        "JS/TS Date already represents an instant, so this Python-specific check is inapplicable there."
    ),
    run=requiring(mentions_any({"python": heads(NAIVE_CALLS)}), check_naive_datetimes),
)
