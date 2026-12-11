import re

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.checks.testing.nondeterministic_tests.typescript import candidate_calls, typescript_nondeterministic_calls
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors, enclosing_functions
from pristine.syntax.python_tests import is_python_test_module

CHECK_ID = "TEST-3"
MENTIONS_NONDETERMINISTIC = mentions_any(
    {
        "python": ("sleep", "random", "now", "today"),
        **dict.fromkeys(SCRIPT_LANGUAGES, ("random", "setTimeout", "Date")),
    }
)
UNSEEDED_EXEMPT = frozenset(
    {"random.seed", "random.Random", "random.SystemRandom", "random.getstate", "random.setstate"}
)
SEEDING_CALLS = frozenset({"random.seed", "random.Random"})
WALL_CLOCK_CALLS = frozenset({"datetime.datetime.now", "datetime.datetime.today", "datetime.date.today"})
PATCH_CALLEES = frozenset({"patch", "patch.object", "monkeypatch.setattr"})
IMPLICIT_MODULES = frozenset({"time", "random"})
PATCHED_SLEEP = re.compile(r"[\"'][\w.]*sleep[\"']")
CLOCK_FREEZE_RE = re.compile(r"\b(?:freezegun|freeze_time|time_machine)\b")
CLOCK_TARGET_RE = re.compile(r"\b(?:datetime|date|time)\b")
LOOP_KINDS = frozenset({"while_statement", "for_statement"})
FIXES = {
    "sleep": "wait on an explicit signal from a fake, or poll for the condition with a deadline, instead of guessing a delay",
    "random": "seed it with random.seed or random.Random(seed), or inject fixed values",
    "clock": "freeze the clock with freezegun or time_machine, or inject a fixed timestamp instead of reading wall-clock time",
}
SCRIPT_FIXES = {
    "random": "inject fixed values or a seeded random generator",
    "clock": "use fake timers, setSystemTime, or an explicit fixed Date instead of reading wall-clock time",
}


def implicit_module_names(source: ParsedFile, heads: set[str]) -> frozenset[str]:
    if not heads:
        return frozenset[str]()
    uses = dict.fromkeys(heads, True)
    for node in source.nodes_of("identifier"):
        if (name := source.text_of(node)) in uses:
            uses[name] &= node.parent is not None and node.parent.child_by_field_name("object") == node
    return frozenset(head for head, is_module in uses.items() if is_module)


def _in_test_function(call: Node) -> bool:
    fn = next(enclosing_functions(call), None)
    return fn is not None and (node_text(fn.child_by_field_name("name")) or "").startswith("test")


def is_tolerated_sleep(call: Node) -> bool:
    fn = next(enclosing_functions(call), None)
    if fn is None or not (node_text(fn.child_by_field_name("name")) or "").startswith("test"):
        return True
    if node_text(call.child_by_field_name("arguments")) == "(0)":
        return True
    for holder in ancestors(call):
        if holder == fn:
            return False
        if holder.type in LOOP_KINDS:
            return True
    return False


def _is_clock_frozen(parsed: ParsedFile, raw_calls: list[tuple[Node, str]]) -> bool:
    if CLOCK_FREEZE_RE.search(parsed.text) is not None:
        return True
    for node, callee in raw_calls:
        if callee not in PATCH_CALLEES and not callee.endswith((".patch", ".patch.object")):
            continue
        args = node.child_by_field_name("arguments")
        if args is not None and CLOCK_TARGET_RE.search(parsed.text_of(args) or "") is not None:
            return True
    return False


def kind_of(qualified: str, *, seeded: bool, clock_frozen: bool) -> str | None:
    if qualified == "time.sleep":
        return "sleep"
    if qualified in WALL_CLOCK_CALLS and not clock_frozen:
        return "clock"
    if (
        qualified.partition(".")[0] == "random"
        and "(" not in qualified
        and not seeded
        and qualified not in UNSEEDED_EXEMPT
    ):
        return "random"
    return None


def nondeterministic_calls(parsed: ParsedFile) -> list[tuple[Node, str, str]]:
    bindings = import_bindings(parsed)
    raw_calls = [(node, callee_of(node)) for node in parsed.nodes_of("call")]
    implicit = implicit_module_names(
        parsed, ({c.partition(".")[0] for _, c in raw_calls} & IMPLICIT_MODULES) - bindings.keys()
    )
    calls = [
        (node, callee, callee if callee.partition(".")[0] in implicit else qualified_callee(callee, bindings) or "")
        for node, callee in raw_calls
    ]
    seeded = any(
        q in SEEDING_CALLS and (args := n.child_by_field_name("arguments")) is not None and args.named_child_count > 0
        for n, _, q in calls
    )
    sleep_patched = PATCHED_SLEEP.search(parsed.text) is not None
    clock_frozen = _is_clock_frozen(parsed, raw_calls)
    return [
        (node, callee, kind)
        for node, callee, qualified in calls
        if (kind := kind_of(qualified, seeded=seeded, clock_frozen=clock_frozen)) is not None
        and not (kind == "sleep" and (sleep_patched or is_tolerated_sleep(node)))
        and not (kind == "clock" and not _in_test_function(node))
    ]


def check_nondeterministic_tests(parsed: ParsedFile) -> list[Finding]:
    if parsed.language == "python":
        calls = nondeterministic_calls(parsed) if is_python_test_module(parsed) else []
    elif parsed.language in SCRIPT_LANGUAGES:
        calls = typescript_nondeterministic_calls(parsed)
    else:
        return []
    return [
        Finding(
            parsed.path,
            line_of(node),
            CHECK_ID,
            Severity.WARNING,
            f"test reads the outside world through '{callee}()'; "
            + (SCRIPT_FIXES.get(kind, FIXES[kind]) if parsed.language in SCRIPT_LANGUAGES else FIXES[kind]),
        )
        for node, callee, kind in calls
    ]


def _needs_check(parsed: ParsedFile) -> bool:
    return (
        parsed.is_test
        and MENTIONS_NONDETERMINISTIC(parsed)
        and (parsed.language == "python" or bool(candidate_calls(parsed)))
    )


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Nondeterministic Test Patterns",
    summary=(
        "Python test modules (test paths that define test functions or classes, and conftest.py) that sleep "
        "directly in a test function outside loops, call module-level random functions without a seed, or read "
        "wall-clock time via datetime.now/datetime.today/date.today without clock freezing or patching. "
        "Files that patch sleep exempt sleeps, a zero sleep is a yield, and a seeded file exempts randomness. "
        "JS/TS/JSX/TSX .test/.spec callbacks check global Math.random, setTimeout, Date.now(), and zero-arg "
        "new Date(); proven Jest/Vitest fake timers in the same callback or enclosing beforeEach/beforeAll hook "
        "exempt timers and wall-clock time, while setSystemTime and spyOn(Date, ...) exempt wall-clock time."
    ),
    run=requiring(_needs_check, check_nondeterministic_tests),
)
