from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_calls import qualified_callee

BASE_SETTINGS = frozenset({"pydantic_settings.BaseSettings", "pydantic.BaseSettings"})
SECRET_WORDS = frozenset(
    {
        "password",
        "passwd",
        "secret",
        "api_key",
        "access_token",
        "refresh_token",
        "auth_token",
        "private_key",
        "client_secret",
        "signing_secret",
        "webhook_secret",
    }
)
PLAIN_STR_ANNOTATIONS = frozenset({"str", "str|None", "None|str"})
OPTIONAL_STR_SUFFIXES = ("Optional[str]", "Union[str,None]", "Union[None,str]")
OPTIONAL_STR_PREFIXES = frozenset({"Optional", "typing.Optional", "Union", "typing.Union"})


def _is_secret_field(name: str) -> bool:
    lowered = name.lower()
    return lowered in SECRET_WORDS or any(lowered.endswith(f"_{word}") for word in SECRET_WORDS)


def _annotated_inner(node: Node) -> Node | None:
    if (
        node.type == "generic_type"
        and len(node.named_children) > 1
        and (node_text(node.named_children[0]) or "").rsplit(".", 1)[-1] == "Annotated"
    ):
        args = node.named_children[1].named_children
        return args[0] if args else None
    if (
        node.type == "subscript"
        and (node_text(node.child_by_field_name("value")) or "").rsplit(".", 1)[-1] == "Annotated"
    ):
        subs = node.children_by_field_name("subscript")
        return subs[0] if subs else None
    return None


def _unwrap_annotated(node: Node | None) -> Node | None:
    while node is not None:
        if node.type in {"type", "parenthesized_expression"} and node.named_children:
            node = node.named_children[0]
        elif (inner := _annotated_inner(node)) is not None:
            node = inner
        else:
            return node
    return None


def _is_plain_str_type(type_node: Node | None) -> bool:
    unwrapped = _unwrap_annotated(type_node)
    if unwrapped is None:
        return False
    compact = "".join((node_text(unwrapped) or "").split()).strip("()")
    if compact in PLAIN_STR_ANNOTATIONS:
        return True
    if not compact.endswith(OPTIONAL_STR_SUFFIXES):
        return False
    prefix = compact[: compact.rfind("[")]
    return prefix in OPTIONAL_STR_PREFIXES or prefix.endswith((".Optional", ".Union"))


def _inherits_base_settings(definition: Node, bindings: dict[str, str]) -> bool:
    bases = definition.child_by_field_name("superclasses")
    if bases is None:
        return False
    return any(
        (qualified_callee(node_text(base) or "", bindings) or "") in BASE_SETTINGS for base in bases.named_children
    )


def _assignment_of(statement: Node) -> Node | None:
    if statement.type == "assignment":
        return statement
    first = (
        statement.named_children[0] if statement.type == "expression_statement" and statement.named_children else None
    )
    return first if first is not None and first.type == "assignment" else None


def _secret_field_finding(parsed: ParsedFile, statement: Node, check_id: str) -> Finding | None:
    assignment = _assignment_of(statement)
    left = None if assignment is None else assignment.child_by_field_name("left")
    name = node_text(left) if left is not None and left.type == "identifier" else None
    annotation = None if assignment is None else assignment.child_by_field_name("type")
    if name is None or not _is_secret_field(name) or not _is_plain_str_type(annotation):
        return None
    message = f"secret field '{name}' on BaseSettings should use 'pydantic.SecretStr' instead of plain 'str'"
    return Finding(parsed.path, line_of(statement), check_id, Severity.ERROR, message)


def settings_secret_findings(parsed: ParsedFile, bindings: dict[str, str], check_id: str) -> Iterator[Finding]:
    for definition in parsed.nodes_of("class_definition"):
        if not _inherits_base_settings(definition, bindings):
            continue
        body = definition.child_by_field_name("body")
        findings = (
            _secret_field_finding(parsed, stmt, check_id) for stmt in ([] if body is None else body.named_children)
        )
        yield from (finding for finding in findings if finding is not None)
