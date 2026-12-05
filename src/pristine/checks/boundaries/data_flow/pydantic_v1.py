from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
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
V1_TOKENS = ("pydantic.v1", "validator", "Config", *V1_METHODS)


def _may_use_pydantic_v1(parsed: ParsedFile) -> bool:
    text = parsed.text
    return parsed.language == "python" and "pydantic" in text and any(token in text for token in V1_TOKENS)


def _imports_pydantic(bindings: dict[str, str]) -> bool:
    return any(
        target == "pydantic" or target.startswith(("pydantic.", "pydantic_settings.")) for target in bindings.values()
    )


def _v1_import_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for node in parsed.nodes_of("import_from_statement", "import_statement"):
        if "pydantic.v1" in (parsed.text_of(node) or ""):
            message = "imports deprecated 'pydantic.v1' compatibility layer; migrate directly to Pydantic v2"
            yield Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, message)


def _decorator_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    for decorator in parsed.nodes_of("decorator"):
        expr = decorator.named_children[0] if decorator.named_children else None
        if expr is None:
            continue
        raw = callee_of(expr) if expr.type == "call" else (parsed.text_of(expr) or "")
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


def _config_class_findings(parsed: ParsedFile, bindings: dict[str, str]) -> Iterator[Finding]:
    message = "deprecated Pydantic v1 inner 'class Config'; use 'model_config = ConfigDict(...)'"
    for definition in parsed.nodes_of("class_definition"):
        if not _inherits_model(definition, bindings):
            continue
        body = definition.child_by_field_name("body")
        yield from (
            Finding(parsed.path, line_of(child), CHECK_ID, Severity.ERROR, message)
            for child in (() if body is None else body.named_children)
            if child.type == "class_definition" and parsed.text_of(child.child_by_field_name("name")) == "Config"
        )


def _v1_method_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for call in parsed.nodes_of("call"):
        fn = call.child_by_field_name("function")
        if fn is None or fn.type != "attribute":
            continue
        method = parsed.text_of(fn.child_by_field_name("attribute")) or ""
        if method in V1_METHODS:
            message = f"deprecated Pydantic v1 method '.{method}()'; {V1_METHODS[method]}"
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.ERROR, message)


def check_pydantic_v1(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python":
        return []
    text, by_type = parsed.text, parsed.nodes_by_type
    findings = list(_v1_import_findings(parsed)) if "pydantic.v1" in text else []
    bindings = import_bindings(parsed)
    if not _imports_pydantic(bindings):
        return sorted(findings, key=lambda finding: finding.line)
    if any(method in text for method in V1_METHODS):
        findings.extend(_v1_method_findings(parsed))
    if "validator" in text and "decorator" in by_type:
        findings.extend(_decorator_findings(parsed, bindings))
    if "Config" in text and "class_definition" in by_type:
        findings.extend(_config_class_findings(parsed, bindings))
    return sorted(findings, key=lambda finding: finding.line)


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Deprecated Pydantic v1 APIs",
    summary=(
        "Deprecated Pydantic v1 imports (pydantic.v1), decorators (@validator, @root_validator), inner 'class Config' "
        "on BaseModel/BaseSettings subclasses, and v1 methods (.parse_obj, .parse_raw, .parse_file, .from_orm, .update_forward_refs)."
    ),
    run=requiring(_may_use_pydantic_v1, check_pydantic_v1),
)
