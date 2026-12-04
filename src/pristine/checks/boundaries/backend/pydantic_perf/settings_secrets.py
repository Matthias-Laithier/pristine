from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of
from pristine.syntax.python_calls import qualified_callee

BASE_SETTINGS = frozenset({"pydantic_settings.BaseSettings", "pydantic.BaseSettings"})
BASE_SETTINGS_BINDINGS = frozenset({"pydantic_settings", "pydantic"}) | BASE_SETTINGS
SECRET_WORDS = frozenset(
    {"password", "passwd", "secret", "api_key", "access_token", "refresh_token"}
    | {"auth_token", "private_key", "client_secret", "signing_secret", "webhook_secret"}
)
SECRET_SUFFIXES = tuple(f"_{word}" for word in SECRET_WORDS)
PLAIN_STR_ANNOTATIONS = frozenset({"str", "str|None", "None|str"})
OPTIONAL_STR_SUFFIXES = ("Optional[str]", "Union[str,None]", "Union[None,str]")
OPTIONAL_STR_PREFIXES = frozenset({"Optional", "typing.Optional", "Union", "typing.Union"})


def _is_secret_field(name: str) -> bool:
    lowered = name.lower()
    return lowered in SECRET_WORDS or lowered.endswith(SECRET_SUFFIXES)


def _annotated_inner(parsed: ParsedFile, node: Node) -> Node | None:
    if (
        node.type == "generic_type"
        and len(node.named_children) > 1
        and (parsed.text_of(node.named_children[0]) or "").rsplit(".", 1)[-1] == "Annotated"
    ):
        args = node.named_children[1].named_children
        return args[0] if args else None
    if (
        node.type == "subscript"
        and (parsed.text_of(node.child_by_field_name("value")) or "").rsplit(".", 1)[-1] == "Annotated"
    ):
        subs = node.children_by_field_name("subscript")
        return subs[0] if subs else None
    return None


def _is_plain_str_type(parsed: ParsedFile, node: Node | None) -> bool:
    while node is not None:
        if node.type in {"type", "parenthesized_expression"} and node.named_children:
            node = node.named_children[0]
        elif (inner := _annotated_inner(parsed, node)) is not None:
            node = inner
        else:
            break
    if node is None:
        return False
    compact = "".join((parsed.text_of(node) or "").split()).strip("()")
    if compact in PLAIN_STR_ANNOTATIONS:
        return True
    if not compact.endswith(OPTIONAL_STR_SUFFIXES):
        return False
    prefix = compact[: compact.rfind("[")]
    return prefix in OPTIONAL_STR_PREFIXES or prefix.endswith((".Optional", ".Union"))


def _inherits_base_settings(parsed: ParsedFile, definition: Node, bindings: dict[str, str]) -> bool:
    bases = definition.child_by_field_name("superclasses")
    return bases is not None and any(
        (qualified_callee(parsed.text_of(base) or "", bindings) or "") in BASE_SETTINGS for base in bases.named_children
    )


def _secret_field_finding(parsed: ParsedFile, statement: Node, check_id: str) -> Finding | None:
    stmt = (
        statement.named_children[0]
        if statement.type == "expression_statement" and statement.named_children
        else statement
    )
    if stmt.type != "assignment":
        return None
    left = stmt.child_by_field_name("left")
    name = parsed.text_of(left) if left is not None and left.type == "identifier" else None
    if name is None or not _is_secret_field(name) or not _is_plain_str_type(parsed, stmt.child_by_field_name("type")):
        return None
    msg = f"secret field '{name}' on BaseSettings should use 'pydantic.SecretStr' instead of plain 'str'"
    return Finding(parsed.path, line_of(statement), check_id, Severity.ERROR, msg)


def settings_secret_findings(parsed: ParsedFile, bindings: dict[str, str], check_id: str) -> Iterator[Finding]:
    if not any(target in BASE_SETTINGS_BINDINGS for target in bindings.values()):
        return
    for definition in parsed.nodes_of("class_definition"):
        if not _inherits_base_settings(parsed, definition, bindings):
            continue
        body = definition.child_by_field_name("body")
        findings = (
            _secret_field_finding(parsed, stmt, check_id) for stmt in (() if body is None else body.named_children)
        )
        yield from (finding for finding in findings if finding is not None)
