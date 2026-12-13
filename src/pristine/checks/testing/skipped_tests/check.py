from collections.abc import Iterator

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.checks.testing import script_scopes as sc
from pristine.checks.testing.skipped_tests.python import CHECK_ID, SKIP_FIX, python_skipped
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_scopes import ancestors

SCRIPT_BASES, SCRIPT_BASE_SET = ("test", "it", "describe"), frozenset({"test", "it", "describe"})
SCRIPT_SKIP_CALLEES = frozenset(
    {f"{b}{m}.skip{s}" for b in SCRIPT_BASES for m in ("", ".concurrent") for s in ("", ".each")}
    | {"test.todo", "it.todo", "xit", "xtest", "xdescribe"}
)
SCRIPT_SKIPIF_CALLEES = frozenset({f"{b}{m}.skipIf" for b in SCRIPT_BASES for m in ("", ".concurrent")})
SCRIPT_RUNIF_CALLEES = frozenset({f"{b}{m}.runIf" for b in SCRIPT_BASES for m in ("", ".concurrent")})
SCRIPT_ONLY_CALLEES = frozenset(
    {f"{b}{m}.only{s}" for b in SCRIPT_BASES for m in ("", ".concurrent") for s in ("", ".each")} | {"fit", "fdescribe"}
)
SCRIPT_MEMBER_PROPS = frozenset({"skip", "skipIf", "runIf", "only", "todo", "each"})
SCRIPT_BARE_CALLEES = frozenset({"xit", "xtest", "xdescribe", "fit", "fdescribe"})
SCRIPT_BRANCH_KINDS = frozenset({"if_statement", "ternary_expression", "switch_statement"})
SCRIPT_TOKENS = ("skip", "runIf", "todo", "xit", "xtest", "xdescribe", "only", "fit", "fdescribe")
MENTIONS_SKIP = mentions_any({"python": ("skip", "xfail"), **dict.fromkeys(SCRIPT_LANGUAGES, SCRIPT_TOKENS)})
ONLY_FIX = "remove focus markers so the rest of the test suite is not skipped"


def _err(path: str, node: Node, message: str) -> Finding:
    return Finding(path, line_of(node), CHECK_ID, Severity.ERROR, message)


def _is_script_const_bool(node: Node | None, *, expected: bool) -> bool:
    if node is None:
        return False
    while node.type == "parenthesized_expression" and node.named_child_count == 1:
        node = node.named_child(0)
    if node.type == ("true" if expected else "false"):
        return True
    if node.type == "binary_expression":
        op = node_text(node.child_by_field_name("operator"))
        same = (node_text(node.child_by_field_name("left")) or "") == (
            node_text(node.child_by_field_name("right")) or ""
        )
        return (op in {"===", "=="} and same) if expected else (op in {"!==", "!="} and same)
    return False


def _framework_imports(parsed: ParsedFile) -> tuple[frozenset[str], frozenset[str]]:
    if "vitest" not in parsed.text and "@jest/globals" not in parsed.text:
        return SCRIPT_BARE_CALLEES, SCRIPT_BASE_SET
    bare, roots = set(SCRIPT_BARE_CALLEES), set(SCRIPT_BASE_SET)
    for stmt in parsed.nodes_by_type.get("import_statement", ()):
        if (parsed.text_of(stmt.child_by_field_name("source")) or "").strip("'\"`") not in sc.FRAMEWORKS:
            continue
        for local, target in sc.imported_names(stmt).items():
            name = target.split(".", 1)[1] if "." in target else target
            bare.add(local) if name in SCRIPT_BARE_CALLEES else None
            roots.add(local) if (target in sc.FRAMEWORKS or name in SCRIPT_BASE_SET) else None
    return frozenset(bare), frozenset(roots)


def _is_script_candidate(fn: Node, parsed: ParsedFile, bare_names: frozenset[str], root_names: frozenset[str]) -> bool:
    if fn.type != "member_expression":
        return fn.type == "identifier" and (parsed.text_of(fn) or "") in bare_names
    prop, obj = parsed.text_of(fn.child_by_field_name("property")), fn.child_by_field_name("object")
    if prop not in SCRIPT_MEMBER_PROPS or (
        prop == "each" and (obj is None or parsed.text_of(obj.child_by_field_name("property")) not in {"skip", "only"})
    ):
        return False
    while obj is not None and obj.type == "member_expression":
        obj = obj.child_by_field_name("object")
    return obj is not None and obj.type == "identifier" and (parsed.text_of(obj) or "") in root_names


def _script_finding(path: str, call: Node, name: str) -> Finding | None:
    if name in SCRIPT_ONLY_CALLEES:
        return _err(path, call, f"focused test '{name}(...)'; {ONLY_FIX}")
    args = call.child_by_field_name("arguments") if name in SCRIPT_SKIPIF_CALLEES | SCRIPT_RUNIF_CALLEES else None
    first = args.named_children[0] if args is not None and args.named_child_count else None
    is_skip = (
        name in SCRIPT_SKIP_CALLEES
        or (name in SCRIPT_SKIPIF_CALLEES and _is_script_const_bool(first, expected=True))
        or (name in SCRIPT_RUNIF_CALLEES and _is_script_const_bool(first, expected=False))
    )
    return (
        None
        if not is_skip or any(h.type in SCRIPT_BRANCH_KINDS for h in ancestors(call))
        else _err(path, call, f"skipped test '{name}(...)'; {SKIP_FIX}")
    )


def _script_skipped(parsed: ParsedFile) -> Iterator[Finding]:
    if not parsed.pure_path.name.endswith(sc.SCRIPT_TEST_SUFFIXES):
        return
    bare_names, root_names = _framework_imports(parsed)
    resolution: sc.ScriptResolution | None = None
    for call in parsed.nodes_of("call_expression"):
        fn = call.child_by_field_name("function")
        if fn is None or not _is_script_candidate(fn, parsed, bare_names, root_names):
            continue
        if resolution is None:
            cached = parsed.derived.get(sc.resolved_tests)
            resolution = cached.resolution if isinstance(cached, sc.ScriptTests) else sc.ScriptResolution()
        q = resolution.qualified(call)
        name = q.split(".", 1)[1] if q.startswith(("vitest.", "@jest/globals.")) else q
        if (finding := _script_finding(parsed.path, call, name)) is not None:
            yield finding


def check_skipped_tests(parsed: ParsedFile) -> list[Finding]:
    if parsed.language == "python":
        return list(python_skipped(parsed))
    return list(_script_skipped(parsed)) if parsed.language in SCRIPT_LANGUAGES else []


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Skipped and Focused Tests",
    summary=(
        "Unconditionally skipped tests (Python @pytest.mark.skip, @pytest.mark.skipif(True/1==1, ...), "
        "@unittest.skipUnless(False, ...), non-strict @pytest.mark.xfail, pytestmark skip/xfail, @unittest.skip, "
        "pytest.skip/self.skipTest including inside 'if True:'; JS/TS *.skip, *.skip.each, *.skipIf(true/1===1), "
        "*.runIf(false), *.todo, xit, xtest, xdescribe) and focused JS/TS tests (*.only, fit, fdescribe)."
    ),
    run=requiring(lambda p: p.is_test and MENTIONS_SKIP(p), check_skipped_tests),
)
