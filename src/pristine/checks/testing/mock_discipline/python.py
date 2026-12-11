from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of, has_unknown_argument
from pristine.syntax.parsing import ParsedFile, line_of
from pristine.syntax.python_calls import import_bindings, keyword_values, positional_arguments, qualified_callee
from pristine.syntax.python_tests import is_python_test_module

CHECK_ID = "TEST-10"
MOCK_CONSTRUCTORS = frozenset(
    {f"{mod}.{cls}" for mod in ("unittest.mock", "mock") for cls in ("Mock", "MagicMock", "AsyncMock")}
)
PATCH_REPLACE_POS = {
    "unittest.mock.patch": 2,
    "mock.patch": 2,
    "unittest.mock.patch.object": 3,
    "mock.patch.object": 3,
}
SPEC_KWS = frozenset({"spec", "spec_set"})
TRUTHY_SPEC_KWS = frozenset({"autospec", "spec", "spec_set"})
REPLACEMENT_KWS = frozenset({"wraps", "new", "new_callable"})
FALSY_SPEC_TYPES = frozenset({"none", "false"})
MOCK_FIX = "pass spec=, spec_set=, or wraps= so attribute mismatches fail fast"
PATCH_FIX = "pass autospec=True, spec=, wraps=, or a concrete replacement"


def _has_mock_spec(arguments: list[Node]) -> bool:
    if has_unknown_argument(arguments):
        return True
    kws = keyword_values(arguments)
    if any(k in kws and kws[k].type not in FALSY_SPEC_TYPES for k in SPEC_KWS):
        return True
    return "wraps" in kws and kws["wraps"].type != "none"


def _has_patch_spec(arguments: list[Node], replace_pos: int) -> bool:
    if has_unknown_argument(arguments) or len(positional_arguments(arguments)) >= replace_pos:
        return True
    kws = keyword_values(arguments)
    if any(k in kws and kws[k].type not in FALSY_SPEC_TYPES for k in TRUTHY_SPEC_KWS):
        return True
    return any(k in kws and kws[k].type != "none" for k in REPLACEMENT_KWS)


def python_mock_discipline(parsed: ParsedFile) -> Iterator[Finding]:
    if not is_python_test_module(parsed):
        return
    bindings = import_bindings(parsed)
    for call in parsed.nodes_of("call"):
        callee = callee_of(call)
        qualified = qualified_callee(callee, bindings)
        if qualified is None:
            continue
        args = call.child_by_field_name("arguments")
        arguments = [] if args is None else args.named_children
        if qualified in MOCK_CONSTRUCTORS and not _has_mock_spec(arguments):
            yield Finding(parsed.path, line_of(call), CHECK_ID, Severity.WARNING, f"unspecced '{callee}()'; {MOCK_FIX}")
        elif (replace_pos := PATCH_REPLACE_POS.get(qualified)) is not None and not _has_patch_spec(
            arguments, replace_pos
        ):
            yield Finding(
                parsed.path, line_of(call), CHECK_ID, Severity.WARNING, f"unspecced '{callee}()'; {PATCH_FIX}"
            )
