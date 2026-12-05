from collections.abc import Callable, Iterator

from pristine.checks.boundaries.data_flow.boundary_parsing.python import CHECK_ID, python_boundary_parsing
from pristine.checks.boundaries.data_flow.boundary_parsing.script_zod import SCRIPT_BOUNDARY_TOKENS
from pristine.checks.boundaries.data_flow.boundary_parsing.scripts import (
    DECLARATION_SUFFIXES,
    script_boundary_parsing,
)
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.reports.findings import Finding
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile

type Detector = Callable[[ParsedFile], Iterator[Finding]]

DETECTORS: dict[str, Detector] = {
    "python": python_boundary_parsing,
    **dict.fromkeys(SCRIPT_LANGUAGES, script_boundary_parsing),
}
PYTHON_DICT_TOKENS = ("dict", "Dict", "Mapping")


def _may_boundary_parse(parsed: ParsedFile) -> bool:
    if parsed.is_test:
        return False
    text = parsed.text
    if parsed.language == "python":
        kinds = parsed.nodes_by_type
        return "function_definition" in kinds and (
            ("json" in text and ("assignment" in kinds or "decorated_definition" in kinds))
            or ("decorated_definition" in kinds and any(token in text for token in PYTHON_DICT_TOKENS))
        )
    if parsed.language not in SCRIPT_LANGUAGES or parsed.path.endswith(DECLARATION_SUFFIXES):
        return False
    if "parse" in text or ".any" in text or (("zod" in text or "z." in text) and "any" in text):
        return True
    by_type = parsed.nodes_by_type
    if ("json" in text or "JSON" in text) and ":" in text and "variable_declarator" in by_type:
        return True
    return ("as_expression" in by_type or "type_assertion" in by_type) and any(
        token in text for token in SCRIPT_BOUNDARY_TOKENS
    )


def check_boundary_parsing(parsed: ParsedFile) -> list[Finding]:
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
    run=requiring(_may_boundary_parse, check_boundary_parsing),
)
