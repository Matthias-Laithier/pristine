import re
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_calls import qualified_callee

MUTABLE_LITERAL_KINDS = frozenset(
    {"list", "dictionary", "set", "list_comprehension", "dictionary_comprehension", "set_comprehension"}
)
MUTABLE_CALLS = frozenset(
    {
        "list",
        "dict",
        "set",
        "bytearray",
        "defaultdict",
        "deque",
        "collections.defaultdict",
        "collections.deque",
        "Counter",
        "collections.Counter",
        "OrderedDict",
        "collections.OrderedDict",
    }
)
EXEMPT_CLASS_BASES = frozenset(
    {
        "BaseModel",
        "BaseSettings",
        "TypedDict",
        "Enum",
        "StrEnum",
        "IntEnum",
        "Flag",
        "IntFlag",
        "NamedTuple",
        "Protocol",
    }
)
CLASS_CONSTANT_ANNOTATIONS = frozenset({"ClassVar", "Final"})
READ_ONLY_COLLECTION_ANNOTATIONS = frozenset({"Mapping", "Sequence", "Collection", "AbstractSet", "Iterable"})
UPPER_CONSTANT = re.compile(r"_*[A-Z][A-Z0-9_]*")


def _is_mutable_value(node: Node | None, bindings: dict[str, str]) -> bool:
    if node is None:
        return False
    if node.type in MUTABLE_LITERAL_KINDS:
        return True
    if node.type != "call":
        return False
    raw = callee_of(node)
    qualified = qualified_callee(raw, bindings) or raw
    return raw in MUTABLE_CALLS or qualified in MUTABLE_CALLS


def _is_dataclass_decorator(child: Node) -> bool:
    if child.type != "decorator" or not child.named_children:
        return False
    expr = child.named_children[0]
    raw = callee_of(expr) if expr.type == "call" else (node_text(expr) or "")
    return raw.rsplit(".", 1)[-1] == "dataclass"


def _is_dataclass(cls: Node) -> bool:
    parent = cls.parent
    return (
        parent is not None
        and parent.type == "decorated_definition"
        and any(_is_dataclass_decorator(child) for child in parent.named_children)
    )


def _has_exempt_class_base(cls: Node) -> bool:
    bases = cls.child_by_field_name("superclasses")
    if bases is None:
        return False
    return any(
        (node_text(child.child_by_field_name("value") if child.type == "subscript" else child) or "").rsplit(".", 1)[-1]
        in EXEMPT_CLASS_BASES
        for child in bases.named_children
    )


def _has_annotation_head(annotation: Node | None, heads: frozenset[str]) -> bool:
    if annotation is None:
        return False
    inner = annotation.named_children[0] if annotation.type == "type" and annotation.named_children else annotation
    head = (
        inner.child_by_field_name("value") or inner.named_child(0)
        if inner.type in {"subscript", "generic_type"} and inner.named_child_count
        else inner
    )
    return (node_text(head) or "").rsplit(".", 1)[-1] in heads


def _is_dunder_or_ctypes_name(name: str) -> bool:
    return name.startswith("_") and name.endswith("_") and bool(name.strip("_"))


def _mutable_default_findings(parsed: ParsedFile, check_id: str, bindings: dict[str, str]) -> Iterator[Finding]:
    for param in parsed.nodes_of("default_parameter", "typed_default_parameter"):
        if not _is_mutable_value(param.child_by_field_name("value"), bindings):
            continue
        name = node_text(param.child_by_field_name("name")) or "<param>"
        msg = f"mutable default argument for parameter '{name}'; default to None and initialize inside the function"
        yield Finding(parsed.path, line_of(param), check_id, Severity.ERROR, msg)


def _class_stmt_finding(
    parsed: ParsedFile, check_id: str, bindings: dict[str, str], stmt: Node, *, dataclass: bool
) -> Finding | None:
    assign = (
        stmt
        if stmt.type == "assignment"
        else (stmt.named_child(0) if stmt.type == "expression_statement" and stmt.named_child_count == 1 else None)
    )
    if assign is None or assign.type != "assignment":
        return None
    left = assign.child_by_field_name("left")
    annotation = assign.child_by_field_name("type")
    if left is None or left.type != "identifier" or _has_annotation_head(annotation, CLASS_CONSTANT_ANNOTATIONS):
        return None
    if not _is_mutable_value(assign.child_by_field_name("right"), bindings):
        return None
    name = node_text(left) or ""
    if dataclass:
        msg = f"mutable default on dataclass field '{name}'; use field(default_factory=...)"
        return Finding(parsed.path, line_of(assign), check_id, Severity.ERROR, msg)
    if (
        UPPER_CONSTANT.fullmatch(name) is not None
        or _is_dunder_or_ctypes_name(name)
        or _has_annotation_head(annotation, READ_ONLY_COLLECTION_ANNOTATIONS)
    ):
        return None
    msg = (
        f"mutable class attribute '{name}' is shared across instances; initialize in __init__ or annotate with ClassVar"
    )
    return Finding(parsed.path, line_of(assign), check_id, Severity.WARNING, msg)


def _class_attr_findings(parsed: ParsedFile, check_id: str, bindings: dict[str, str]) -> Iterator[Finding]:
    for cls in parsed.nodes_of("class_definition"):
        body = cls.child_by_field_name("body")
        dataclass = _is_dataclass(cls)
        if body is None or (not dataclass and _has_exempt_class_base(cls)):
            continue
        yield from (
            finding
            for stmt in body.named_children
            if (finding := _class_stmt_finding(parsed, check_id, bindings, stmt, dataclass=dataclass)) is not None
        )


def core_trap_findings(parsed: ParsedFile, check_id: str, bindings: dict[str, str]) -> Iterator[Finding]:
    if parsed.is_test:
        return
    yield from _mutable_default_findings(parsed, check_id, bindings)
    yield from _class_attr_findings(parsed, check_id, bindings)
