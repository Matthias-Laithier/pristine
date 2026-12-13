from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.injection.python.execution import scan_execution
from pristine.checks.boundaries.data_flow.injection.python.sql import scan_sql
from pristine.checks.boundaries.data_flow.injection.scripts.injection import scan_script
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "SAFE-6"


def scan_python(parsed: ParsedFile) -> Iterator[tuple[Node, str]]:
    if "call" not in parsed.nodes_by_type:
        return
    yield from scan_sql(parsed)
    yield from scan_execution(parsed)


def check_injection(parsed: ParsedFile) -> list[Finding]:
    if parsed.language == "python":
        injections: Iterator[tuple[Node, str]] = scan_python(parsed)
    elif parsed.language in SCRIPT_LANGUAGES:
        injections = scan_script(parsed)
    else:
        return []
    return [Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, message) for node, message in injections]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Injection Patterns",
    summary=(
        "Injection-prone construction: Python SQL built by formatting or concatenation, shell commands, eval, "
        "pickle, and unsafe yaml.load; JS/TS/JSX/TSX non-literal markup, child_process exec of built strings, "
        "Prisma raw unsafe queries, and eval."
    ),
    run=check_injection,
)
