from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "DEP-4"
SCRIPT_INDEX_STEM = "index"
STAR_EXPORT_EXCLUSIONS = frozenset({"export_clause", "namespace_export"})
SCRIPT_LANGUAGE_SET = frozenset(SCRIPT_LANGUAGES)
SUMMARY = "JS/TS: export * from a relative module in an index file. Tests are exempt."


def script_findings(parsed: ParsedFile) -> list[Finding]:
    if "*" not in parsed.text or "export_statement" not in parsed.nodes_by_type or parsed.is_test:
        return []
    out: list[Finding] = []
    for stmt in parsed.root.named_children:
        if stmt.type != "export_statement":
            continue
        token_kinds = {child.type for child in stmt.children}
        source = parsed.text_of(stmt.child_by_field_name("source")) or ""
        if "*" in token_kinds and not (token_kinds & STAR_EXPORT_EXCLUSIONS) and source.strip("'\"").startswith("."):
            msg = f"index re-exports every name of {source}; export the public names explicitly"
            out.append(Finding(parsed.path, line_of(stmt), CHECK_ID, Severity.WARNING, msg))
    return out


def check_export_contract(parsed: ParsedFile) -> list[Finding]:
    if parsed.language not in SCRIPT_LANGUAGE_SET:
        return []
    name = parsed.path[max(parsed.path.rfind("/"), parsed.path.rfind("\\")) + 1 :]
    stem = name[:dot] if (dot := name.rfind(".")) > 0 else name
    return script_findings(parsed) if stem == SCRIPT_INDEX_STEM else []


CHECK = FileCheck(CHECK_ID, "Export Contracts", SUMMARY, check_export_contract)
