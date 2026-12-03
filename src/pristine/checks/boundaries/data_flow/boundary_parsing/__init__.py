from collections.abc import Callable, Iterator
from pathlib import PurePath

from pristine.checks.boundaries.data_flow.boundary_parsing.python import CHECK_ID, python_boundary_parsing
from pristine.checks.boundaries.data_flow.boundary_parsing.scripts import script_boundary_parsing
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile

type Detector = Callable[[ParsedFile], Iterator[Finding]]

DETECTORS: dict[str, Detector] = {
    "python": python_boundary_parsing,
    **dict.fromkeys(SCRIPT_LANGUAGES, script_boundary_parsing),
}
REQUIRED_TEXT = {
    "python": ("json", "loads", "dict", "Dict", "Mapping"),
    **dict.fromkeys(
        SCRIPT_LANGUAGES,
        (
            "JSON.parse",
            ".json",
            ".text",
            ".formData",
            "Storage",
            "z.any",
            ".parse(",
            ".parseAsync(",
            "searchParams",
            "URLSearchParams",
            "Object.fromEntries",
            "useLoaderData",
            "useRouteLoaderData",
            "history.state",
        ),
    ),
}


def check_boundary_parsing(parsed: ParsedFile) -> list[Finding]:
    if is_test_path(PurePath(parsed.path)):
        return []
    detector = DETECTORS.get(parsed.language)
    return [] if detector is None else list(detector(parsed))


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Unvalidated Boundary Parsing",
    summary=(
        "Unvalidated external data parsing: TypeScript type assertions (as T / <T>), direct typed assignments, "
        "or two-step casts on JSON.parse, *.json(), *.text(), *.formData(), web storage, searchParams, "
        "Object.fromEntries, router loader data, and history.state reads, plus z.any() and discarded Zod "
        ".parse()/.parseAsync() results (use an explicit Zod schema and assign its parsed output); Python route "
        "handlers accepting raw dict bodies (including Optional/Union/Annotated/list wrappers) or raw *.json() "
        "without Pydantic validation, and functions hand-parsing decoded JSON via chained .get().get() or 3+ "
        "manual key lookups (use Pydantic BaseModel). Tests and .d.ts are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_boundary_parsing),
)
