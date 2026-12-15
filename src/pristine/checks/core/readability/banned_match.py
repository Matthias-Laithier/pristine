from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "STR-26"
PYTHON_LANGUAGE = "python"
MATCH_KIND = "match_statement"
MATCH_KEYWORD = "match"
MESSAGE = "Python match/case statements are banned; use if/elif/else instead (or a dict literal for 3+ constant values)"


def _mentions_match(parsed: ParsedFile) -> bool:
    return parsed.language == PYTHON_LANGUAGE and MATCH_KEYWORD in parsed.text


def check_banned_match(parsed: ParsedFile) -> list[Finding]:
    findings = []
    for node in parsed.nodes_of(MATCH_KIND):
        findings.append(Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, MESSAGE))
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Banned Python Match Statements",
    summary="Python match/case statements. Use if/elif/else instead (or a dict literal for 3+ constant values).",
    run=requiring(_mentions_match, check_banned_match),
)
