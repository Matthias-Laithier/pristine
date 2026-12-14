from collections.abc import Iterator

from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.reports.findings import Finding, Severity
from pristine.syntax import parsing as sp

LENGTH_LEAK_MSG = "JSX '{expr} && ...' renders literal '0' when empty; write '{expr} > 0 && ...' or use a ternary"


def length_leak_findings(parsed: sp.ParsedFile, check_id: str) -> Iterator[Finding]:
    if ".length" not in parsed.text or "&&" not in parsed.text:
        return
    for expr in parsed.nodes_of("jsx_expression"):
        if expr.named_child_count != 1:
            continue
        parent = expr.parent
        if parent is not None and parent.type == "jsx_attribute":
            continue
        inner = jn.unwrap_parens(expr.named_child(0))
        if inner is None or inner.type != "binary_expression":
            continue
        if parsed.text_of(inner.child_by_field_name("operator")) != "&&":
            continue
        left = jn.unwrap_parens(inner.child_by_field_name("left"))
        if (
            left is not None
            and left.type == "member_expression"
            and parsed.text_of(left.child_by_field_name("property")) == "length"
        ):
            txt = parsed.text_of(left) or "items.length"
            yield Finding(parsed.path, sp.line_of(expr), check_id, Severity.WARNING, LENGTH_LEAK_MSG.format(expr=txt))
