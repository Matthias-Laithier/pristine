import re

from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "STR-30"
FORMAT = re.compile(r"(?:#|;)\s*(?:fmt\s*:\s*(?:off|skip)|yapf\s*:\s*disable)\b", re.IGNORECASE)
NOQA = re.compile(r"#\s*(?:(?:ruff|flake8)\s*:\s*)?noqa\b([^#;]*)", re.IGNORECASE)
CODE = re.compile(r"[A-Z]+\d+\b", re.IGNORECASE)


def _bypass(comment: str) -> str | None:
    if FORMAT.search(comment):
        return "remove the formatter bypass and format the code"
    for match in NOQA.finditer(comment):
        suffix = match[1].strip()
        if not suffix.startswith(":") or not CODE.match(suffix[1:].strip()):
            return "replace blanket noqa with a targeted rule code or fix the violation"
        if "E501" in CODE.findall(suffix.upper()):
            return "split the line instead of suppressing E501"
    return None


def check_bypasses(parsed: ParsedFile) -> list[Finding]:
    return [
        Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, message)
        for node in parsed.nodes_of("comment")
        if (message := _bypass(parsed.text_of(node) or "")) is not None
    ]


CHECK = FileCheck(
    CHECK_ID,
    "Python Formatter and Linter Bypasses",
    "Python fmt: off, fmt: skip, yapf: disable, blanket noqa and E501 suppressions, including Ruff and Flake8 directives.",
    check_bypasses,
)
