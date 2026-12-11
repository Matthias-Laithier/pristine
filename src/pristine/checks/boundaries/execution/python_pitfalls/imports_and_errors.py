from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.nodes import NESTED_SCOPE_KINDS
from pristine.syntax.parsing import ParsedFile, function_name, line_of, node_text, owned_nodes
from pristine.syntax.python_scopes import ancestors

LEGACY_PACKAGES: dict[str, str] = {
    "jose": "use 'PyJWT' instead of unmaintained 'python-jose'",
    "passlib": "use 'pwdlib' or 'argon2-cffi' instead of 'passlib'",
    "pytz": "use stdlib 'zoneinfo' instead of 'pytz'",
    "pkg_resources": "use stdlib 'importlib.metadata' instead of 'pkg_resources'",
    "distutils": "'distutils' was removed in Python 3.12; use 'setuptools' or stdlib alternatives",
    "async_asgi_testclient": "use 'httpx.AsyncClient' with 'ASGITransport' instead of 'async_asgi_testclient'",
}
OPTIONAL_IMPORT_ERRORS = frozenset({"ImportError", "ModuleNotFoundError"})
EXCEPT_BOUNDARIES = NESTED_SCOPE_KINDS | {"except_clause", "except_group_clause"}
TRY_CLAUSE_KINDS = frozenset({"except_clause", "except_group_clause", "else_clause", "finally_clause"})


def _import_target_root(name: Node) -> str:
    target = name.child_by_field_name("name") if name.type == "aliased_import" else name
    return (node_text(target) or "").split(".", 1)[0]


def _imported_roots(node: Node) -> list[str]:
    if node.type == "import_statement":
        return [root for name in node.children_by_field_name("name") if (root := _import_target_root(name))]
    module = node.child_by_field_name("module_name")
    if module is None or module.type != "dotted_name":
        return []
    root = (node_text(module) or "").split(".", 1)[0]
    return [root] if root else []


def _clause_catches_import_error(clause: Node) -> bool:
    if clause.type != "except_clause":
        return False
    caught = clause.child_by_field_name("value")
    if caught is not None and caught.type == "as_pattern" and caught.named_children:
        caught = caught.named_children[0]
    if caught is None:
        return False
    raw = (node_text(caught) or "").strip("()")
    return any(part.strip().rsplit(".", 1)[-1] in OPTIONAL_IMPORT_ERRORS for part in raw.split(","))


def _catches_import_error(try_stmt: Node) -> bool:
    return any(_clause_catches_import_error(child) for child in try_stmt.named_children)


def _is_type_checking_if(holder: Node) -> bool:
    cond = node_text(holder.child_by_field_name("condition")) or ""
    return holder.type == "if_statement" and cond.rsplit(".", 1)[-1] == "TYPE_CHECKING"


def _is_exempt_inline_import(node: Node) -> bool:
    child = node
    for holder in ancestors(node):
        if holder.type == "function_definition":
            return function_name(holder) == "__getattr__"
        if _is_type_checking_if(holder) or (
            holder.type == "try_statement"
            and child == holder.child_by_field_name("body")
            and _catches_import_error(holder)
        ):
            return True
        child = holder
    return False


def _has_from_clause(raise_stmt: Node) -> bool:
    return any(child.type == "from" for child in raise_stmt.children)


def _is_bare_raise(stmt: Node) -> bool:
    return stmt.type == "raise_statement" and stmt.named_child_count == 0


def _legacy_import_findings(parsed: ParsedFile, check_id: str, node: Node) -> Iterator[Finding]:
    for root in _imported_roots(node):
        if (hint := LEGACY_PACKAGES.get(root)) is not None:
            yield Finding(
                parsed.path, line_of(node), check_id, Severity.ERROR, f"imports legacy package '{root}'; {hint}"
            )


def _import_findings(parsed: ParsedFile, check_id: str) -> Iterator[Finding]:
    for node in parsed.nodes_of("import_statement", "import_from_statement"):
        yield from _legacy_import_findings(parsed, check_id, node)
        if parsed.is_test:
            continue
        enclosing = next((holder for holder in ancestors(node) if holder.type == "function_definition"), None)
        if enclosing is not None and not _is_exempt_inline_import(node):
            msg = f"inline import inside function '{function_name(enclosing)}'; move imports to module top level"
            yield Finding(parsed.path, line_of(node), check_id, Severity.WARNING, msg)


def _unchained_raises(parsed: ParsedFile, check_id: str, clause: Node) -> Iterator[Finding]:
    block = clause.named_children[-1] if clause.named_children else None
    if block is None or block.type != "block":
        return
    for node in owned_nodes(block, EXCEPT_BOUNDARIES):
        if node.type != "raise_statement" or node.named_child_count == 0 or _has_from_clause(node):
            continue
        raised = node.named_child(0)
        if raised is None or raised.type != "call":
            continue
        msg = "raises a new exception inside except without chaining; use 'raise ... from err' (or 'from None')"
        yield Finding(parsed.path, line_of(node), check_id, Severity.WARNING, msg)


def _redundant_try_finding(parsed: ParsedFile, check_id: str, try_stmt: Node) -> Finding | None:
    clauses = [child for child in try_stmt.named_children if child.type in TRY_CLAUSE_KINDS]
    if len(clauses) != 1 or clauses[0].type != "except_clause":
        return None
    block = clauses[0].named_children[-1] if clauses[0].named_children else None
    if block is None or block.type != "block":
        return None
    stmts = [child for child in block.named_children if child.type != "comment"]
    if len(stmts) != 1 or not _is_bare_raise(stmts[0]):
        return None
    return Finding(
        parsed.path,
        line_of(try_stmt),
        check_id,
        Severity.WARNING,
        "redundant try/except that only re-raises; remove the try wrapper",
    )


def _exception_findings(parsed: ParsedFile, check_id: str) -> Iterator[Finding]:
    if parsed.is_test:
        return
    for clause in parsed.nodes_of("except_clause"):
        yield from _unchained_raises(parsed, check_id, clause)
    for try_stmt in parsed.nodes_of("try_statement"):
        if (finding := _redundant_try_finding(parsed, check_id, try_stmt)) is not None:
            yield finding


def imports_and_errors_findings(parsed: ParsedFile, check_id: str) -> Iterator[Finding]:
    yield from _import_findings(parsed, check_id)
    yield from _exception_findings(parsed, check_id)
