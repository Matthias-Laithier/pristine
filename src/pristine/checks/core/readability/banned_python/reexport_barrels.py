from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "STR-29"
PYTHON_LANGUAGE = "python"
PACKAGE_INIT = "__init__.py"
EXEMPT_SUFFIXES = ("/__init__.py", "\\__init__.py", ".pyi")
MIGRATION_FOLDER_MARKER = "migration"
MIGRATION_FOLDER_NAMES = frozenset({"alembic", "migrate"})
IGNORED_STATEMENTS = frozenset({"comment", "pass_statement"})
IMPORT_STATEMENTS = frozenset({"import_statement", "import_from_statement", "future_import_statement"})
FROM_IMPORT = "import_from_statement"
MESSAGE = "Pure Python re-export module is banned; remove the barrel and import directly from the owning modules"
SUMMARY = (
    "Named Python .py modules whose only executable statements are imports, including at least one from-import. "
    "__init__.py (covered by STR-20), .pyi stubs, tests, and migration directories are exempt."
)


def _is_exempt(parsed: ParsedFile) -> bool:
    if parsed.path == PACKAGE_INIT or parsed.path.endswith(EXEMPT_SUFFIXES) or parsed.is_test:
        return True
    return any(
        (low := part.lower()) in MIGRATION_FOLDER_NAMES or MIGRATION_FOLDER_MARKER in low
        for part in parsed.pure_path.parent.parts
    )


def _can_be_reexport_barrel(parsed: ParsedFile) -> bool:
    return (
        parsed.language == PYTHON_LANGUAGE
        and not _is_exempt(parsed)
        and "from" in parsed.text
        and "import" in parsed.text
    )


def check_reexport_barrels(parsed: ParsedFile) -> list[Finding]:
    statements = [node for node in parsed.root.named_children if node.type not in IGNORED_STATEMENTS]
    if statements and statements[0].type == "docstring":
        statements = statements[1:]
    if not statements or any(node.type not in IMPORT_STATEMENTS for node in statements):
        return []
    first_from_import = next((node for node in statements if node.type == FROM_IMPORT), None)
    if first_from_import is None:
        return []
    return [Finding(parsed.path, line_of(first_from_import), CHECK_ID, Severity.ERROR, MESSAGE)]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Python Re-Export Barrel Modules",
    summary=SUMMARY,
    run=requiring(_can_be_reexport_barrel, check_reexport_barrels),
)
