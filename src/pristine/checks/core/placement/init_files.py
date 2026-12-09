from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "STR-20"
PACKAGE_INIT = "__init__.py"
INIT_SUFFIXES = ("/__init__.py", "\\__init__.py")
PYTHON_LANGUAGE = "python"
MIGRATION_FOLDER_MARKER = "migration"
MIGRATION_FOLDER_NAMES = frozenset({"alembic", "migrate"})
MESSAGE = "__init__.py must be empty; move definitions and re-exports to named modules"


def _is_python_init(parsed: ParsedFile) -> bool:
    return parsed.language == PYTHON_LANGUAGE and (parsed.path == PACKAGE_INIT or parsed.path.endswith(INIT_SUFFIXES))


def _is_exempt(parsed: ParsedFile) -> bool:
    if parsed.is_test:
        return True
    return any(
        (low := part.lower()) in MIGRATION_FOLDER_NAMES or MIGRATION_FOLDER_MARKER in low
        for part in parsed.pure_path.parent.parts
    )


def check_init_files(parsed: ParsedFile) -> list[Finding]:
    if not _is_python_init(parsed) or _is_exempt(parsed):
        return []
    return [
        Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, MESSAGE)
        for node in parsed.root.named_children
        if node.type != "comment"
    ]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Empty __init__.py",
    summary="Python __init__.py files containing any statement. Tests and migration directories are exempt.",
    run=requiring(_is_python_init, check_init_files),
)
