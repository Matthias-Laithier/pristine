lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, is_docstring, line_of

CHECK_ID = "STR-21"
PYTHON_LANGUAGE = "python"
DEFINITION_KINDS = ("class_definition", "function_definition")
KIND_NAMES = {"class_definition": "class", "function_definition": "function"}
MESSAGE = "{kind} '{name}' has an empty body; implement the body or remove the unused definition"


def _is_python(parsed: ParsedFile) -> bool:
    return parsed.language == PYTHON_LANGUAGE


def _is_empty(node: Node) -> bool:
    body = node.child_by_field_name("body")
    statements = [] if body is None else [child for child in body.named_children if child.type != "comment"]
    return not statements or all(is_docstring(statement) for statement in statements)


def check_empty_bodies(parsed: ParsedFile) -> list[Finding]:
    findings = []
    for node in parsed.nodes_of(*DEFINITION_KINDS):
        if not _is_empty(node):
            continue
        name = parsed.text_of(node.child_by_field_name("name")) or "<anonymous>"
        kind = KIND_NAMES[node.type]
        findings.append(
            Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, MESSAGE.format(kind=kind, name=name))
        )
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="No Empty Class or Function Bodies",
    summary=(
        "Python classes and functions whose body contains only docstrings; add pass, ..., or real code. "
        "A pass or ... marks an intentional empty body."
    ),
    run=requiring(_is_python, check_empty_bodies),
)
