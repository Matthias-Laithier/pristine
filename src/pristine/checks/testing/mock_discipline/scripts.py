from collections.abc import Iterator

from pristine.checks.testing.script_scopes import ScriptResolution, ScriptTests, resolved_tests
from pristine.clients.literals import string_content
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "TEST-10"
MODULE_MOCK_CALLS = frozenset(
    {
        "vi.mock",
        "vi.doMock",
        "vitest.vi.mock",
        "vitest.vi.doMock",
        "jest.mock",
        "jest.unstable_mockModule",
        "@jest/globals.jest.mock",
        "@jest/globals.jest.unstable_mockModule",
    }
)
INTERNAL_PREFIXES = ("./", "../", "@/", "~/", "src/")
STATIC_ASSET_SUFFIXES = (
    ".css",
    ".scss",
    ".sass",
    ".less",
    ".svg",
    ".png",
    ".jpg",
    ".jpeg",
    ".webp",
    ".gif",
    ".ico",
    ".woff",
    ".woff2",
    ".json",
)
MODULE_MOCK_FIX = "exercise real internal modules and restrict module mocking to external boundaries"


def _resolution_for(parsed: ParsedFile) -> ScriptResolution:
    cached = parsed.derived.get(resolved_tests)
    return cached.resolution if isinstance(cached, ScriptTests) else ScriptResolution()


def _is_internal_code_specifier(specifier: str | None) -> bool:
    if specifier is None or not specifier.startswith(INTERNAL_PREFIXES):
        return False
    return not specifier.split("?", 1)[0].lower().endswith(STATIC_ASSET_SUFFIXES)


def script_mock_discipline(parsed: ParsedFile) -> Iterator[Finding]:
    resolution = _resolution_for(parsed)
    for call in parsed.nodes_of("call_expression"):
        if resolution.qualified(call) not in MODULE_MOCK_CALLS:
            continue
        args = call.child_by_field_name("arguments")
        if args is None or not args.named_child_count:
            continue
        specifier = string_content(args.named_children[0])
        if _is_internal_code_specifier(specifier):
            callee = callee_of(call)
            msg = f"internal module mock '{callee}(\"{specifier}\")'; {MODULE_MOCK_FIX}"
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, msg)
