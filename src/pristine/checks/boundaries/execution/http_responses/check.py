from collections.abc import Callable, Iterator

from pristine.checks.boundaries.execution.http_responses.python import CHECK_ID, python_http_responses
from pristine.checks.boundaries.execution.http_responses.scripts import script_http_responses
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile

type Detector = Callable[[ParsedFile], Iterator[Finding]]

DETECTORS: dict[str, Detector] = {
    "python": python_http_responses,
    **dict.fromkeys(SCRIPT_LANGUAGES, script_http_responses),
}
PYTHON_LIBS = ("requests", "httpx", "aiohttp")
PYTHON_BODY_TOKENS = ("json", "text", "content")
SCRIPT_BODY_TOKENS = ("json", "text", "arrayBuffer", "blob")


def _may_read_http_response(parsed: ParsedFile) -> bool:
    if parsed.is_test:
        return False
    text = parsed.text
    if parsed.language == "python":
        return any(lib in text for lib in PYTHON_LIBS) and any(tok in text for tok in PYTHON_BODY_TOKENS)
    return parsed.language in SCRIPT_LANGUAGES and "fetch" in text and any(tok in text for tok in SCRIPT_BODY_TOKENS)


def check_http_responses(parsed: ParsedFile) -> list[Finding]:
    detector = DETECTORS.get(parsed.language)
    return [] if detector is None else list(detector(parsed))


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Unchecked HTTP Responses",
    summary=(
        "Consuming HTTP response bodies without checking status: JS/TS/JSX/TSX fetch responses read via "
        ".json()/.text()/.arrayBuffer()/.blob() without checking .ok or .status; Python requests/httpx "
        "responses read via .json()/.text/.content without raise_for_status() or status checks. Tests are exempt."
    ),
    run=requiring(_may_read_http_response, check_http_responses),
)
