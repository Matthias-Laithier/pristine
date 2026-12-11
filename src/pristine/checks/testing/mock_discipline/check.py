from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.checks.testing.mock_discipline.python import CHECK_ID, python_mock_discipline
from pristine.checks.testing.mock_discipline.scripts import script_mock_discipline
from pristine.reports.findings import Finding
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile

MENTIONS_MOCK = mentions_any(
    {
        "python": ("Mock", "patch"),
        **dict.fromkeys(SCRIPT_LANGUAGES, ("mock", "doMock", "unstable_mockModule")),
    }
)


def check_mock_discipline(parsed: ParsedFile) -> list[Finding]:
    if parsed.language == "python":
        return list(python_mock_discipline(parsed))
    if parsed.language in SCRIPT_LANGUAGES:
        return list(script_mock_discipline(parsed))
    return []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Over-Mocking and Unspecced Mocks",
    summary=(
        "Python test modules that construct Mock/MagicMock/AsyncMock without spec=, spec_set=, or wraps=, or call "
        "patch/patch.object without autospec=True, spec=, spec_set=, wraps=, new=, new_callable=, or a positional "
        "replacement. JS/TS/JSX/TSX test files that mock relative or local internal modules with vi.mock, vi.doMock, "
        "jest.mock, or jest.unstable_mockModule."
    ),
    run=requiring(lambda p: p.is_test and MENTIONS_MOCK(p), check_mock_discipline),
)
