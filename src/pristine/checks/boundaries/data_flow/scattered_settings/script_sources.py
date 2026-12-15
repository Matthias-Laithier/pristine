from collections.abc import Mapping

lazy from tree_sitter import Node

from pristine.clients.literals import string_content
from pristine.clients.script_calls import DECLARING_SCOPES, VAR_SCOPES, ScriptScopes, bound_names
from pristine.syntax.parsing import ParsedFile, node_text
from pristine.syntax.python_scopes import ancestors

SCRIPT_COMMENT_KINDS = frozenset({"comment", "line_comment", "block_comment"})
UNWRAP_EXPR_KINDS = frozenset(
    {"parenthesized_expression", "non_null_expression", "as_expression", "satisfies_expression"}
)
REQUIRE_CLAUSE_ARITY = 2
CjsSourceTable = dict[int, dict[str, tuple[str, bool]]]


def non_comment_children(node: Node) -> list[Node]:
    return [c for c in node.named_children if c.type not in SCRIPT_COMMENT_KINDS]


def first_non_comment_child(node: Node) -> Node | None:
    return next((c for c in node.named_children if c.type not in SCRIPT_COMMENT_KINDS), None)


def unwrap_expr(node: Node | None) -> Node | None:
    while node is not None and node.type in UNWRAP_EXPR_KINDS and (inner := first_non_comment_child(node)) is not None:
        node = inner
    return node


def script_string_literal(node: Node | None) -> str | None:
    if node is None:
        return None
    if node.type == "string":
        return string_content(node)
    if node.type == "template_string" and not any(c.type == "template_substitution" for c in node.named_children):
        return (node_text(node) or "").strip("`")
    return None


def property_key_name(parsed: ParsedFile, key: Node | None) -> str | None:
    if key is None:
        return None
    if key.type == "computed_property_name":
        return script_string_literal(first_non_comment_child(key))
    return script_string_literal(key) if key.type == "string" else parsed.text_of(key)


def import_require_bindings(parsed: ParsedFile) -> dict[str, str]:
    out: dict[str, str] = {}
    for clause in parsed.nodes_of("import_require_clause"):
        parts = non_comment_children(clause)
        if len(parts) < REQUIRE_CLAUSE_ARITY:
            continue
        name, src = parsed.text_of(parts[0]), script_string_literal(parts[1])
        if name is not None and src is not None:
            out[name] = src
    return out


def require_module_literal(parsed: ParsedFile, node: Node | None) -> str | None:
    inner = unwrap_expr(node)
    if inner is None or inner.type != "call_expression":
        return None
    if parsed.text_of(inner.child_by_field_name("function")) != "require":
        return None
    args = inner.child_by_field_name("arguments")
    return script_string_literal(first_non_comment_child(args)) if args is not None else None


def _require_source(parsed: ParsedFile, decl: Node) -> tuple[str, str | None] | None:
    val = unwrap_expr(decl.child_by_field_name("value"))
    if val is None:
        return None
    if (src := require_module_literal(parsed, val)) is not None:
        return src, None
    if val.type not in {"member_expression", "subscript_expression"}:
        return None
    if (src := require_module_literal(parsed, val.child_by_field_name("object"))) is None:
        return None
    prop = (
        parsed.text_of(val.child_by_field_name("property"))
        if val.type == "member_expression"
        else script_string_literal(unwrap_expr(val.child_by_field_name("index")))
    )
    return (src, prop) if prop is not None and prop else None


def _namespace_import_names(parsed: ParsedFile) -> set[str]:
    return {
        parsed.text_of(ident) or ""
        for stmt in parsed.nodes_of("import_statement")
        for clause in stmt.named_children
        if clause.type == "import_clause"
        for ns in clause.named_children
        if ns.type == "namespace_import" and (ident := first_non_comment_child(ns)) is not None
    }


def _decl_owner(decl: Node) -> Node | None:
    is_var = decl.parent is not None and decl.parent.type == "variable_declaration"
    targets = VAR_SCOPES if is_var else DECLARING_SCOPES
    return next((scope for scope in ancestors(decl) if scope.type in targets), None)


def namespace_and_cjs_sources(parsed: ParsedFile) -> tuple[frozenset[str], CjsSourceTable]:
    namespaces = _namespace_import_names(parsed)
    cjs: CjsSourceTable = {}
    for name, src in import_require_bindings(parsed).items():
        cjs.setdefault(parsed.root.id, {})[name] = (src, True)
    for decl in parsed.nodes_of("variable_declarator"):
        if (req := _require_source(parsed, decl)) is None or (owner := _decl_owner(decl)) is None:
            continue
        src, prop = req
        left = decl.child_by_field_name("name")
        is_ns = prop is None and left is not None and left.type == "identifier"
        base = f"{src}/{prop}" if prop is not None else src
        bucket = cjs.setdefault(owner.id, {})
        for name in bound_names(left):
            target = (
                base
                if (is_ns or (prop is not None and left is not None and left.type == "identifier"))
                else f"{base}/{name}"
            )
            bucket[name] = (target, is_ns)
    return frozenset(namespaces), cjs


def resolved_callee_source(
    call: Node,
    head: str,
    bindings: dict[str, str],
    namespaces: frozenset[str],
    cjs: CjsSourceTable,
    scopes: ScriptScopes,
    declared_by_scope: Mapping[int, set[str]],
) -> tuple[str | None, bool]:
    for scope in ancestors(call):
        if scope.type not in DECLARING_SCOPES:
            continue
        if (entry := cjs.get(scope.id, {}).get(head)) is not None:
            return entry
        if scope.type != "program" and head in declared_by_scope.get(scope.id, ()):
            return None, False
    if scopes.is_shadowed(call, head, include_imports=False):
        return None, False
    return bindings.get(head), head in namespaces
