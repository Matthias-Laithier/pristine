from pristine.checks.boundaries.execution.python_pitfalls.async_hygiene import async_hygiene_findings
from pristine.checks.boundaries.execution.python_pitfalls.closures import closure_trap_findings
from pristine.checks.boundaries.execution.python_pitfalls.core_traps import core_trap_findings
from pristine.checks.boundaries.execution.python_pitfalls.imports_and_errors import imports_and_errors_findings
from pristine.checks.boundaries.execution.python_pitfalls.runtime_footguns import runtime_footgun_findings
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding
from pristine.syntax.parsing import ParsedFile
from pristine.syntax.python_calls import import_bindings

CHECK_ID = "SAFE-40"


def check_python_pitfalls(parsed: ParsedFile) -> list[Finding]:
    if parsed.language != "python":
        return []
    bindings = import_bindings(parsed)
    findings = [
        *async_hygiene_findings(parsed, CHECK_ID, bindings),
        *core_trap_findings(parsed, CHECK_ID, bindings),
        *closure_trap_findings(parsed, CHECK_ID),
        *imports_and_errors_findings(parsed, CHECK_ID),
        *runtime_footgun_findings(parsed, CHECK_ID, bindings),
    ]
    findings.sort(key=lambda finding: (finding.line, finding.message))
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Python Async Hygiene, Mutable Defaults, Closures, and Legacy Packages",
    summary=(
        "Python pitfalls: cargo-cult async def without async operations, asyncio.run() inside async def or library "
        "modules, deprecated asyncio.get_event_loop(), mutable default arguments and class/dataclass defaults, "
        "late-binding closures in loops and comprehensions, inline function imports (exempting optional-import "
        "try/except, __getattr__, and TYPE_CHECKING), legacy packages (jose, passlib, pytz, pkg_resources, "
        "distutils, async_asgi_testclient), unchained raises inside except blocks, and redundant try/except: raise."
    ),
    run=check_python_pitfalls,
)
