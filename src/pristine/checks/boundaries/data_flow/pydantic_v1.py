from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee

CHECK_ID = "SAFE-24"
V1_DECORATORS = {
    "pydantic.validator": "use '@field_validator' in Pydantic v2",
    "pydantic.root_validator": "use '@model_validator' in Pydantic v2",
}
V1_METHODS = {
    "parse_obj": "use 'model_validate(...)' in Pydantic v2",
    "parse_raw": "use 'model_validate_json(...)' in Pydantic v2",
    "parse_file": "read the file and call 'model_validate_json(...)' in Pydantic v2",
    "from_orm": "use 'model_validate(..., from_attributes=True)' in Pydantic v2",
    "update_forward_refs": "use 'model_rebuild()' in Pydantic v2",
}
MODEL_BASES = frozenset({"pydantic.BaseModel", "pydantic_settings.BaseSettings"})
REQUIRED_TEXT = {
    "python": (
        "pydantic",
        "BaseModel",
        "BaseSettings",
        "parse_obj",
        "parse_raw",
        "parse_file",
        "from_orm",
        "update_forward_refs",
    ),
}


def _imports_pydantic(bindings: dict[str, str]) -> bool:
    return any(
        target == "pydantic" or target.startswith(("pydantic.", "pydantic_settings.")) for target in bindings.values()
    )


def _v1_import_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for node in parsed.nodes_of("import_from_statement", "import_statement"):
        text = node_text(node) or ""
        if "pydantic.v1" in text:
            message = "imports deprecated 'pydantic.v1' compatibility layer; migrate directly to Pydantic v2"
            yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, message)


def _decorator_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for decorator in parsed.nodes_of("decorator"):
        expr = decorator.named_children[0] if decorator.named_children else None
        if expr is None:
            continue
        raw = callee_of(expr) if expr.type == "call" else (node_text(expr) or "")
        qualified = qualified_callee(raw, bindings) or ""
        if qualified in V1_DECORATORS:
            message = f"deprecated Pydantic v1 decorator '@{raw}'; {V1_DECORATORS[qualified]}"
            yield Finding(parsed.path, line_of(decorator), CHECK_ID, Severity.ERROR, message)


def _inherits_model(definition: Node, bindings: dict[str, str]) -> bool:
    bases = definition.child_by_field_name("superclasses")
    if bases is None:
        return False
    return any(
        (qualified_callee(node_text(base) or "", bindings) or "") in MODEL_BASES for base in bases.named_children
    )


def _inner_config_nodes(definition: Node) -> Iterator[Node]:
    body = definition.child_by_field_name("body")
    for child in [] if body is None else body.named_children:
        if child.type == "class_definition" and node_text(child.child_by_field_name("name")) == "Config":
            yield child


def _config_class_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for definition in parsed.nodes_of("class_definition"):
        if not _inherits_model(definition, bindings):
            continue
        for config in _inner_config_nodes(definition):
            message = "deprecated Pydantic v1 inner 'class Config'; use 'model_config = ConfigDict(...)'"
            yield Finding(parsed.path, line_of(config), CHECK_ID, Severity.ERROR, message)


def _v1_method_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for call in parsed.nodes_of("call"):
        callee = callee_of(call)
        if "." not in callee:
            continue
        method = callee.rsplit(".", 1)[-1]
        if method in V1_METHODS:
            message = f"deprecated Pydantic v1 method '.{method}()'; {V1_METHODS[method]}"
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message)


def check_pydantic_v1(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python":
        return []
    bindings = import_bindings(parsed)
    findings = list(_v1_import_findings(parsed))
    if _imports_pydantic(bindings):
        findings.extend(_v1_method_findings(parsed))
        findings.extend(_decorator_findings(parsed, bindings))
        findings.extend(_config_class_findings(parsed, bindings))
    return sorted(findings, key=lambda finding: finding.line)


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Deprecated Pydantic v1 APIs",
    summary=(
        "Deprecated Pydantic v1 imports (pydantic.v1), decorators (@validator, @root_validator), inner 'class Config' "
        "on BaseModel/BaseSettings subclasses, and v1 methods (.parse_obj, .parse_raw, .parse_file, .from_orm, .update_forward_refs)."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_pydantic_v1),
)
