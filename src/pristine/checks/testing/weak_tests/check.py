from pristine.checks.definitions import FileCheck
from pristine.checks.testing.weak_tests.python import CHECK_ID, python_weak_tests
from pristine.checks.testing.weak_tests.scripts import script_weak_tests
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
    title="Assertion-Free and Existence-Only Tests",
    summary=(
        "Python test_* functions and JS/TS/JSX/TSX test/it callbacks with no assertions (error), or whose only "
        "assertions check bare existence or truthiness such as 'assert x is not None' or 'toBeDefined()' (warning)."
    ),
    run=check_weak_tests,
)
