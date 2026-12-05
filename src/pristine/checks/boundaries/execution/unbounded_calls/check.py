from pristine.checks.boundaries.execution.unbounded_calls.python_calls import scan_python
from pristine.checks.boundaries.execution.unbounded_calls.script_calls import scan_script
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "SAFE-3"
SCANNERS = dict.fromkeys(SCRIPT_LANGUAGES, scan_script) | {"python": scan_python}


def _may_call_unbounded(parsed: ParsedFile) -> bool:
    text = parsed.text
    if parsed.language == "python":
        kinds = parsed.nodes_by_type
        return "call" in kinds and (
            "import_statement" in kinds or "import_from_statement" in kinds or "timeout" in text
        )
    return (
        parsed.language in SCRIPT_LANGUAGES
        and "call_expression" in parsed.nodes_by_type
        and ("fetch" in text or "axios" in text)
    )


def check_unbounded_calls(parsed: ParsedFile) -> list[Finding]:
    scanner = SCANNERS.get(parsed.language)
    violations = () if scanner is None else scanner(parsed)
    return [
        Finding(
            parsed.path,
            line_of(node),
            CHECK_ID,
            call.severity,
            f"'{callee}' runs without a timeout or deadline; {call.fix}",
        )
        for node, callee, call in violations
    ]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Missing External Deadlines",
    summary=(
        "Known external calls without a timeout: Python requests, subprocess, urlopen, socket, smtplib, "
        "aiohttp.ClientSession, openai/anthropic/mistralai clients, redis (socket_timeout), asyncpg "
        "(timeout/command_timeout), and explicit timeout=None on httpx or HTTP client methods; "
        "server-side JS/TS/JSX/TSX fetch without signal and axios without timeout."
    ),
    run=requiring(_may_call_unbounded, check_unbounded_calls),
)
