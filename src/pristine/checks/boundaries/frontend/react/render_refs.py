from collections.abc import Callable

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.reports.findings import Finding, Severity
from pristine.syntax import parsing as sp

USE_REF_CALLEES = frozenset({"useRef", "React.useRef"})
USE_STATE_CALLEES = frozenset({"useState", "React.useState"})
NULLISH_LITERALS = frozenset({"null", "undefined"})
NULL_EQ_OPS = frozenset({"==", "==="})
ASSIGN_KINDS = frozenset({"assignment_expression", "augmented_assignment_expression"})
REF_FIX = (
    "do not read or write ref.current during render; move ref access into an event handler, ref callback, "
    "or external-store subscriber (never useEffect)"
)
SETTER_FIX = "do not call a useState setter unconditionally during render; derive state or guard the update"

type RoleLookup = Callable[[sp.ParsedFile, Node], tuple[bool, bool]]


def _ref_current_name(parsed: sp.ParsedFile, node: Node | None) -> str:
    if node is None or node.type != "member_expression":
        return ""
    obj = node.child_by_field_name("object")
    prop = node.child_by_field_name("property")
    if obj is None or obj.type != "identifier" or parsed.text_of(prop) != "current":
        return ""
    return parsed.text_of(obj) or ""


def _null_check_ref(parsed: sp.ParsedFile, cond: Node | None) -> tuple[str, Node] | None:
    expr = jn.unwrap_parens(cond)
    if expr is None:
        return None
    if expr.type == "unary_expression" and parsed.text_of(expr.child_by_field_name("operator")) == "!":
        arg = jn.unwrap_parens(expr.child_by_field_name("argument"))
        name = _ref_current_name(parsed, arg)
        return (name, arg) if name and arg is not None else None
    if expr.type != "binary_expression" or parsed.text_of(expr.child_by_field_name("operator")) not in NULL_EQ_OPS:
        return None
    left = jn.unwrap_parens(expr.child_by_field_name("left"))
    right = jn.unwrap_parens(expr.child_by_field_name("right"))
    if (name := _ref_current_name(parsed, left)) and left is not None and parsed.text_of(right) in NULLISH_LITERALS:
        return name, left
    if (name := _ref_current_name(parsed, right)) and right is not None and parsed.text_of(left) in NULLISH_LITERALS:
        return name, right
    return None


def _single_stmt(node: Node | None) -> Node | None:
    if node is None or node.type != "statement_block":
        return node
    stmts = jn.non_comment_children(node)
    return stmts[0] if len(stmts) == 1 else None


def _lazy_init_ids(parsed: sp.ParsedFile, fn: Node, refs: set[str]) -> set[int]:
    exempt: set[int] = set()
    body = fn.child_by_field_name("body")
    if body is None:
        return exempt
    lo, hi = body.start_byte, body.end_byte
    for stmt in parsed.nodes_of("if_statement"):
        if stmt.start_byte < lo or stmt.end_byte > hi or stmt.child_by_field_name("alternative") is not None:
            continue
        if jn.enclosing_body_function(stmt) != fn:
            continue
        checked = _null_check_ref(parsed, stmt.child_by_field_name("condition"))
        if checked is None or checked[0] not in refs:
            continue
        inner = _single_stmt(stmt.child_by_field_name("consequence"))
        assign = (
            jn.unwrap_parens(inner.named_child(0))
            if inner is not None and inner.type == "expression_statement" and inner.named_child_count == 1
            else None
        )
        lhs = (
            assign.child_by_field_name("left")
            if assign is not None and assign.type == "assignment_expression"
            else None
        )
        if lhs is not None and _ref_current_name(parsed, lhs) == checked[0]:
            exempt.update((checked[1].id, lhs.id))
    return exempt


def _is_write(node: Node) -> bool:
    parent = node.parent
    if parent is None:
        return False
    if parent.type in ASSIGN_KINDS and parent.child_by_field_name("left") == node:
        return True
    return parent.type == "update_expression"


def _collect_refs(parsed: sp.ParsedFile, role_fn: RoleLookup) -> tuple[dict[int, Node], dict[int, set[str]]]:
    fns: dict[int, Node] = {}
    by_fn: dict[int, set[str]] = {}
    for decl in parsed.nodes_of("variable_declarator"):
        target = decl.child_by_field_name("name")
        val = (
            jn.unwrap_parens(decl.child_by_field_name("value"))
            if target is not None and target.type == "identifier"
            else None
        )
        if target is None or val is None or val.type != "call_expression":
            continue
        if jn.callee_text(parsed, val) not in USE_REF_CALLEES:
            continue
        name = parsed.text_of(target) or ""
        if name and (fn := jn.enclosing_body_function(decl)) is not None and any(role_fn(parsed, fn)):
            by_fn.setdefault(fn.id, set()).add(name)
            fns[fn.id] = fn
    return fns, by_fn


def _ref_finding(parsed: sp.ParsedFile, node: Node, name: str, check_id: str) -> tuple[int, Finding]:
    verb = "writes" if _is_write(node) else "reads"
    msg = f"{verb} '{name}.current' during render; {REF_FIX}"
    return node.start_byte, Finding(parsed.path, sp.line_of(node), check_id, Severity.ERROR, msg)


def collect_ref_accesses(
    parsed: sp.ParsedFile,
    role_fn: RoleLookup,
    check_id: str,
) -> tuple[dict[int, Node], dict[int, list[tuple[int, Finding]]]]:
    if "useRef" not in parsed.text or ".current" not in parsed.text:
        return {}, {}
    fns, by_fn = _collect_refs(parsed, role_fn)
    if not by_fn:
        return {}, {}
    exempt_cache: dict[int, set[int]] = {}
    seen: set[tuple[int, int, str]] = set()
    hits: dict[int, list[tuple[int, Finding]]] = {}
    for node in parsed.nodes_of("member_expression"):
        if not (name := _ref_current_name(parsed, node)):
            continue
        fn = jn.enclosing_body_function(node)
        if fn is None or name not in by_fn.get(fn.id, ()):
            continue
        exempt = exempt_cache.setdefault(fn.id, _lazy_init_ids(parsed, fn, by_fn[fn.id]))
        key = (fn.id, sp.line_of(node), name)
        if node.id in exempt or key in seen:
            continue
        seen.add(key)
        hits.setdefault(fn.id, []).append(_ref_finding(parsed, node, name, check_id))
    return fns, hits


def _second_array_slot(pat: Node) -> Node | None:
    slot = 0
    for child in pat.children:
        slot += child.type == ","
        if child.is_named and child.type != "comment" and slot == 1:
            return child
    return None


def _unconditional_setters(parsed: sp.ParsedFile, fn: Node, setters: set[str], check_id: str) -> list[Finding]:
    body = fn.child_by_field_name("body")
    found: list[Finding] = []
    for s in body.named_children if body is not None and body.type == "statement_block" else ():
        is_expr = s.type == "expression_statement" and s.named_child_count == 1
        expr = jn.unwrap_parens(s.named_child(0)) if is_expr else None
        if expr is not None and expr.type == "call_expression" and (c := jn.callee_text(parsed, expr)) in setters:
            msg = f"unconditional '{c}()' call in render body; {SETTER_FIX}"
            found.append(Finding(parsed.path, sp.line_of(expr), check_id, Severity.ERROR, msg))
    return found


def collect_setters(
    parsed: sp.ParsedFile, role_fn: RoleLookup, check_id: str
) -> tuple[dict[int, Node], dict[int, list[Finding]]]:
    fns: dict[int, Node] = {}
    by_fn: dict[int, set[str]] = {}
    for d in parsed.nodes_of("variable_declarator"):
        p = d.child_by_field_name("name")
        v = jn.unwrap_parens(d.child_by_field_name("value")) if p is not None and p.type == "array_pattern" else None
        if p is None or v is None or v.type != "call_expression" or jn.callee_text(parsed, v) not in USE_STATE_CALLEES:
            continue
        slot = _second_array_slot(p)
        sname = parsed.text_of(slot) or "" if slot is not None and slot.type == "identifier" else ""
        if sname and (fn := jn.enclosing_body_function(d)) is not None and role_fn(parsed, fn)[0]:
            by_fn.setdefault(fn.id, set()).add(sname)
            fns[fn.id] = fn
    setters = {
        fid: found for fid, s in by_fn.items() if (found := _unconditional_setters(parsed, fns[fid], s, check_id))
    }
    return fns, setters
