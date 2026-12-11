from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.nodes import NESTED_SCOPE_KINDS
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of, node_text, owned_nodes
from pristine.syntax.python_scopes import own_nodes, parameters

CONTAINER_METHODS = frozenset({"append", "extend", "add", "setdefault", "insert"})
COMPREHENSION_COLLECTION_KINDS = frozenset({"list_comprehension", "dictionary_comprehension", "set_comprehension"})
CLOSURE_WRAPPERS = frozenset({"parenthesized_expression", "tuple", "list", "pair", "dictionary"})


def _target_names(node: Node | None) -> set[str]:
    if node is None:
        return set()
    if node.type == "identifier":
        name = node_text(node) or ""
        return {name} if name and name != "_" else set()
    return {name for child in node.named_children for name in _target_names(child)}


def _is_non_reference_identifier(node: Node) -> bool:
    parent = node.parent
    if parent is None:
        return False
    if parent.type == "attribute" and parent.child_by_field_name("attribute") == node:
        return True
    return parent.type == "keyword_argument" and parent.child_by_field_name("name") == node


def _free_references(body: Node | None, bound: set[str]) -> set[str]:
    if body is None:
        return set()
    return {
        name
        for node in all_nodes(body)
        if node.type == "identifier"
        and not _is_non_reference_identifier(node)
        and (name := node_text(node) or "")
        and name not in bound
    }


def _lambda_param_name(child: Node) -> str:
    if child.type == "identifier":
        return node_text(child) or ""
    if child.type in {"default_parameter", "typed_default_parameter"}:
        return node_text(child.child_by_field_name("name")) or ""
    if child.type in {"list_splat_pattern", "dictionary_splat_pattern"} and child.named_children:
        return node_text(child.named_children[0]) or ""
    return ""


def _lambda_param_names(node: Node) -> set[str]:
    params = node.child_by_field_name("parameters")
    return set() if params is None else {name for child in params.named_children if (name := _lambda_param_name(child))}


def _escapes_via_container_or_return(node: Node) -> bool:
    current = node
    while current.parent is not None and current.parent.type in CLOSURE_WRAPPERS:
        current = current.parent
    parent = current.parent
    if parent is None:
        return False
    if parent.type == "return_statement":
        return True
    if parent.type == "assignment":
        left = parent.child_by_field_name("left")
        return left is not None and left.type == "subscript"
    if parent.type == "argument_list" and parent.parent is not None and parent.parent.type == "call":
        return callee_of(parent.parent).rsplit(".", 1)[-1] in CONTAINER_METHODS
    return False


def _name_escapes_in_block(block: Node, name: str) -> bool:
    return any(
        node.type == "identifier" and node_text(node) == name and _escapes_via_container_or_return(node)
        for node in own_nodes(block, NESTED_SCOPE_KINDS)
    )


def _assigned_name(node: Node) -> str | None:
    parent = node.parent
    left = parent.child_by_field_name("left") if parent is not None and parent.type == "assignment" else None
    return node_text(left) if left is not None and left.type == "identifier" else None


def _comprehension_lambdas(body: Node) -> list[Node]:
    if body.type == "lambda":
        return [body]
    return [
        node
        for node in owned_nodes(body, NESTED_SCOPE_KINDS)
        if node.type == "lambda" and (node.parent is None or node.parent.type in CLOSURE_WRAPPERS)
    ]


def _comprehension_closure_findings(parsed: ParsedFile, check_id: str) -> Iterator[Finding]:
    for comp in parsed.nodes_of(*COMPREHENSION_COLLECTION_KINDS):
        targets = {
            name
            for child in comp.named_children
            if child.type == "for_in_clause"
            for name in _target_names(child.child_by_field_name("left"))
        }
        body = comp.child_by_field_name("body")
        if not targets or body is None:
            continue
        yield from (
            Finding(
                parsed.path,
                line_of(lam),
                check_id,
                Severity.WARNING,
                f"closure captures loop variable '{captured[0]}' by late binding; bind it via a default argument",
            )
            for lam in _comprehension_lambdas(body)
            if (
                captured := sorted(
                    _free_references(lam.child_by_field_name("body"), _lambda_param_names(lam)) & targets
                )
            )
        )


def _loop_node_finding(parsed: ParsedFile, check_id: str, body: Node, node: Node, targets: set[str]) -> Finding | None:
    if node.type == "lambda":
        captured = sorted(_free_references(node.child_by_field_name("body"), _lambda_param_names(node)) & targets)
        if not captured:
            return None
        assigned = _assigned_name(node)
        if _escapes_via_container_or_return(node) or (assigned is not None and _name_escapes_in_block(body, assigned)):
            msg = f"closure captures loop variable '{captured[0]}' by late binding; bind it via a default argument"
            return Finding(parsed.path, line_of(node), check_id, Severity.WARNING, msg)
        return None
    if node.type != "function_definition":
        return None
    fn_name = node_text(node.child_by_field_name("name")) or ""
    captured = sorted(_free_references(node.child_by_field_name("body"), set(parameters(node))) & targets)
    if captured and fn_name and _name_escapes_in_block(body, fn_name):
        msg = f"closure '{fn_name}' captures loop variable '{captured[0]}' by late binding; bind it via a default argument"
        return Finding(parsed.path, line_of(node), check_id, Severity.WARNING, msg)
    return None


def _loop_closure_findings(parsed: ParsedFile, check_id: str) -> Iterator[Finding]:
    for loop in parsed.nodes_of("for_statement"):
        targets = _target_names(loop.child_by_field_name("left"))
        body = loop.child_by_field_name("body")
        if not targets or body is None:
            continue
        yield from (
            finding
            for node in own_nodes(body, NESTED_SCOPE_KINDS)
            if (finding := _loop_node_finding(parsed, check_id, body, node, targets)) is not None
        )


def closure_trap_findings(parsed: ParsedFile, check_id: str) -> Iterator[Finding]:
    if parsed.is_test:
        return
    yield from _comprehension_closure_findings(parsed, check_id)
    yield from _loop_closure_findings(parsed, check_id)
