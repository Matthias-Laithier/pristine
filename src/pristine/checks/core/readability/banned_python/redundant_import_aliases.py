lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "STR-28"
PYTHON_LANGUAGE = "python"
ALIASED_IMPORT = "aliased_import"
AS_KEYWORD = "as"
SUMMARY = (
    "Redundant Python self-aliases (import x as x, from m import x as x) used as PEP 484 re-export markers. "
    "Tests and .pyi stubs are exempt."
)


def _can_contain_redundant_alias(parsed: ParsedFile) -> bool:
    return (
        parsed.language == PYTHON_LANGUAGE
        and not parsed.is_test
        and not parsed.path.endswith(".pyi")
        and AS_KEYWORD in parsed.text
    )


def _redundant_name(parsed: ParsedFile, node: Node) -> str | None:
    imported = parsed.text_of(node.child_by_field_name("name"))
    alias = parsed.text_of(node.child_by_field_name("alias"))
    if imported is not None and alias is not None and imported == alias:
        return imported
    return None


def check_redundant_import_aliases(parsed: ParsedFile) -> list[Finding]:
    matches: list[tuple[Node, str]] = []
    for node in parsed.nodes_of(ALIASED_IMPORT):
        name = _redundant_name(parsed, node)
        if name is not None:
            matches.append((node, name))
    matches.sort(key=lambda item: (item[0].start_byte, item[0].end_byte))
    findings: list[Finding] = []
    for node, name in matches:
        message = (
            f"Redundant Python import alias '{name} as {name}' is banned; "
            "drop the redundant alias and import directly from the owning module"
        )
        findings.append(Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, message))
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Redundant Python Import Aliases",
    summary=SUMMARY,
    run=requiring(_can_contain_redundant_alias, check_redundant_import_aliases),
)
