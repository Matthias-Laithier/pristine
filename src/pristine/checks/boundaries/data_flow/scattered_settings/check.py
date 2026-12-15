from pristine.checks.boundaries.data_flow.scattered_settings.python.reads import python_read_lines
from pristine.checks.boundaries.data_flow.scattered_settings.rules import CHECK_ID, MESSAGE
from pristine.checks.boundaries.data_flow.scattered_settings.script.reads import script_read_lines
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile

MENTIONS_ENVIRONMENT = mentions_any(
    {"python": ("env", "_Environ"), **dict.fromkeys(SCRIPT_LANGUAGES, ("env", "ProcessEnv"))}
)


def check_scattered_settings(parsed: ParsedFile) -> list[Finding]:
    if parsed.language in SCRIPT_LANGUAGES:
        lines = script_read_lines(parsed)
    elif parsed.language == "python":
        lines = python_read_lines(parsed)
    else:
        return []
    return [Finding(parsed.path, line, CHECK_ID, Severity.WARNING, MESSAGE) for line in lines]


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Scattered Settings Reads",
    summary=(
        "Python reads of app settings outside config/settings modules or folders and BaseSettings modules: "
        "os.environ[...], os.environ.get/pop/setdefault, os.getenv, passing os.environ or proven env aliases "
        "to non-subprocess non-settings calls, and UPPER_CASE lookups on env-map parameters or os.environ aliases. "
        "Tests, pytest hooks, WSGI handlers, and OS process variables are exempt. JS/TS process.env and node:process "
        "env reads, destructuring, forwarding proven env sources to non-subprocess non-settings calls, and UPPER_CASE "
        "lookups on env-map parameters or process.env aliases outside config/settings modules or folders and known "
        "tool *.config.* files; tests, .d.ts files, process variables, NODE_ENV/NODE_OPTIONS/NEXT_RUNTIME, and "
        "framework public-env prefixes are exempt."
    ),
    run=requiring(lambda p: not p.is_test and MENTIONS_ENVIRONMENT(p), check_scattered_settings),
)
