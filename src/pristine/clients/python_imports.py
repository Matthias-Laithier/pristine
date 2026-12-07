from collections import defaultdict
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text, typed_nodes
from pristine.syntax.python_scopes import ancestors

TYPE_CHECKING_CONDITIONS = frozenset({"TYPE_CHECKING", "typing.TYPE_CHECKING"})
PLAIN_IMPORT_KIND = "import_statement"
FROM_IMPORT_KIND = "import_from_statement"
IF_KIND = "if_statement"
RAISE_KIND = "raise_statement"

type AttributeUses = dict[str, set[str]]


def is_type_checking_only(node: Node) -> bool:
    return any(
        ancestor.type == IF_KIND and node_text(ancestor.child_by_field_name("condition")) in TYPE_CHECKING_CONDITIONS
        for ancestor in ancestors(node)
    )


def attribute_uses(source: Node | ParsedFile) -> AttributeUses:
    uses: AttributeUses = defaultdict(set)
    for node in typed_nodes(source, "attribute"):
        owner = node_text(node.child_by_field_name("object"))
        if owner is not None:
            uses[owner].add(node_text(node.child_by_field_name("attribute")) or "")
    return uses


def imported_name(name: Node) -> str:
    return node_text(name.child_by_field_name("name") or name) or ""


def bound_name(name: Node) -> str:
    return node_text(name.child_by_field_name("alias")) or imported_name(name)


def qualified(module: str, name: str) -> str:
    return f"{module}.{name}" if name else module


def called_references(source: Node | ParsedFile) -> set[str]:
    refs: set[str] = set()
    for call in typed_nodes(source, "call"):
        if call.parent is None or call.parent.type == RAISE_KIND:
            continue
        parts = callee_of(call).split("(", 1)[0].split(".")
        prefix = parts[0]
        refs.add(prefix)
        for part in parts[1:]:
            prefix = f"{prefix}.{part}"
            refs.add(prefix)
    return refs


def plain_import_targets(statement: Node, uses: AttributeUses, called: set[str]) -> Iterator[str]:
    for name in statement.children_by_field_name("name"):
        module, bound = imported_name(name), bound_name(name)
        attributes = uses.get(bound) or {""}
        yield from (qualified(module, attribute) for attribute in attributes if qualified(bound, attribute) in called)


def from_import_targets(statement: Node, called: set[str]) -> Iterator[str]:
    module = node_text(statement.child_by_field_name("module_name")) or ""
    names = [name for name in statement.children_by_field_name("name") if bound_name(name) in called]
    yield from (qualified(module, imported_name(name)) for name in names)


def _statement_heads(statement: Node) -> Iterator[str]:
    if statement.type == FROM_IMPORT_KIND:
        module = node_text(statement.child_by_field_name("module_name")) or ""
        if module:
            yield module.split(".", 1)[0]
        return
    for name in statement.children_by_field_name("name"):
        module = imported_name(name)
        if module:
            yield module.split(".", 1)[0]


def python_import_targets(
    source: Node | ParsedFile, packages: frozenset[str] | None = None
) -> Iterator[tuple[str, int]]:
    package_heads = None if packages is None else frozenset(pkg.split(".", 1)[0] for pkg in packages)
    statements = [
        statement
        for statement in typed_nodes(source, PLAIN_IMPORT_KIND, FROM_IMPORT_KIND)
        if (package_heads is None or any(head in package_heads for head in _statement_heads(statement)))
        and not is_type_checking_only(statement)
    ]
    if not statements:
        return
    called = called_references(source)
    uses = attribute_uses(source) if any(s.type == PLAIN_IMPORT_KIND for s in statements) else {}
    for statement in statements:
        targets = (
            plain_import_targets(statement, uses, called)
            if statement.type == PLAIN_IMPORT_KIND
            else from_import_targets(statement, called)
        )
        yield from ((target, line_of(statement)) for target in targets)
