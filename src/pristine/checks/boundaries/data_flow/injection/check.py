import re
from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.boundaries.data_flow.injection.python.execution import SQL_START, scan_execution, scan_sql
from pristine.checks.boundaries.data_flow.injection.scripts.injection import scan_script
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "SAFE-6"
QUOTED_SQL = re.compile(r"[\"']" + SQL_START.pattern, re.IGNORECASE)
PYTHON_EXECUTION_TOKENS = ("eval", "exec", "system", "popen", "output", "shell", "pickle", "yaml")


def scan_python(parsed: ParsedFile) -> Iterator[tuple[Node, str]]:
    if "call" not in parsed.nodes_by_type:
        return
    if QUOTED_SQL.search(parsed.text) is not None:
        yield from scan_sql(parsed)
    if any(token in parsed.text for token in PYTHON_EXECUTION_TOKENS):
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
