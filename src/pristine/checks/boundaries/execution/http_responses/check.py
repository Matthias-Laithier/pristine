from collections.abc import Callable, Iterator
from pathlib import PurePath

from pristine.checks.boundaries.execution.http_responses.python import CHECK_ID, python_http_responses
from pristine.checks.boundaries.execution.http_responses.scripts import script_http_responses
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile

type Detector = Callable[[ParsedFile], Iterator[Finding]]

DETECTORS: dict[str, Detector] = {
    "python": python_http_responses,
    **dict.fromkeys(SCRIPT_LANGUAGES, script_http_responses),
}
REQUIRED_TEXT = {
    "python": ("requests", "httpx", "aiohttp"),
    **dict.fromkeys(SCRIPT_LANGUAGES, ("fetch",)),
}


def check_http_responses(parsed: ParsedFile) -> list[Finding]:
    if is_test_path(PurePath(parsed.path)):
        return []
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
    run=requiring(mentions_any(REQUIRED_TEXT), check_http_responses),
)
