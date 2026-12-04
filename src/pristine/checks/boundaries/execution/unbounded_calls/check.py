from pristine.checks.boundaries.execution.unbounded_calls.python_calls import PYTHON_REQUIRED_TEXT, scan_python
from pristine.checks.boundaries.execution.unbounded_calls.script_calls import scan_script
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.reports.findings import Finding
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "SAFE-3"
REQUIRED_TEXT = {"python": PYTHON_REQUIRED_TEXT, **dict.fromkeys(SCRIPT_LANGUAGES, ("fetch", "axios"))}
SCANNERS = dict.fromkeys(SCRIPT_LANGUAGES, scan_script) | {"python": scan_python}


def check_unbounded_calls(parsed: ParsedFile) -> list[Finding]:
    scanner = SCANNERS.get(parsed.language)
    violations = [] if scanner is None else scanner(parsed)
    return [
        Finding(
            parsed.path,
            line_of(violation.node),
            CHECK_ID,
            violation.call.severity,
            f"'{violation.callee}' runs without a timeout or deadline; {violation.call.fix}",
        )
        for violation in violations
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
    run=requiring(mentions_any(REQUIRED_TEXT), check_unbounded_calls),
)
