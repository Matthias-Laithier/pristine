from pristine.checks.definitions import FileCheck
from pristine.checks.testing.weak_tests.python import python_weak_tests
from pristine.checks.testing.weak_tests.scripts import script_weak_tests
from pristine.checks.testing.weak_tests.shared import CHECK_ID
from pristine.reports.findings import Finding
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile


def check_weak_tests(parsed: ParsedFile) -> list[Finding]:
    if not parsed.is_test:
        return []
    if parsed.language == "python":
        return list(python_weak_tests(parsed))
    if parsed.language in SCRIPT_LANGUAGES:
        return list(script_weak_tests(parsed))
    return []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Assertion-Free and Weak Tests",
    summary=(
        "Python test_* functions and JS/TS/JSX/TSX test/it callbacks with no assertions (error), or whose only "
        "assertions check bare existence or truthiness ('assert x is not None', 'toBeDefined()'), only verify mock "
        "calls ('assert_called*', 'toHaveBeenCalled*'), or are all nested inside conditionals or loops (warning)."
    ),
    run=check_weak_tests,
)
