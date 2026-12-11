lazy from tree_sitter import Node

from pristine.checks.testing.script_scopes import (
    ScriptResolution,
    callback,
    framework_call,
    owned_calls,
    resolve,
    script_tests,
)
from pristine.syntax.calls import callee_of, calls_of
from pristine.syntax.parsing import ParsedFile, node_text
from pristine.syntax.python_scopes import ancestors

FAKE_TIMERS = frozenset(
    {"vi.useFakeTimers", "jest.useFakeTimers", "vitest.vi.useFakeTimers", "@jest/globals.jest.useFakeTimers"}
)
REAL_TIMERS = frozenset(name.replace("useFakeTimers", "useRealTimers") for name in FAKE_TIMERS)
SET_SYSTEM_TIME = frozenset(name.replace("useFakeTimers", "setSystemTime") for name in FAKE_TIMERS)
SPY_ON = frozenset(name.replace("useFakeTimers", "spyOn") for name in FAKE_TIMERS)
HOOKS = frozenset({"beforeEach", "beforeAll"})
SUITES = frozenset({"describe"})
CALL_KINDS = {"Math.random": "random", "setTimeout": "sleep", "Date.now": "clock"}
CLOCK_SETUP_TOKENS = ("useFakeTimers", "setSystemTime", "spyOn")
type Candidates = list[tuple[Node, str]]


def is_suite(holder: Node, resolution: ScriptResolution) -> bool:
    return holder.type == "program" or (holder.type == "call_expression" and framework_call(holder, SUITES, resolution))


def direct_setup(call: Node, owner: Node) -> bool:
    for holder in ancestors(call):
        if holder == owner:
            return True
        if holder.type not in {"expression_statement", "statement_block", "await_expression"}:
            return False
    return False


def _is_date_spy(call: Node, name: str) -> bool:
    if name not in SPY_ON:
        return False
    args = call.child_by_field_name("arguments")
    return args is not None and bool(args.named_child_count) and node_text(args.named_children[0]) == "Date"


def _direct_spy(call: Node, owner: Node) -> bool:
    node = call
    while (
        node.parent is not None
        and node.parent.type == "member_expression"
        and node.parent.child_by_field_name("object") == node
        and node.parent.parent is not None
        and node.parent.parent.type == "call_expression"
        and node.parent.parent.child_by_field_name("function") == node.parent
    ):
        node = node.parent.parent
    return direct_setup(node, owner)


def _scan_state(scope: Node, resolution: ScriptResolution, before: int | None, *, clock: bool) -> bool:
    state = False
    for call in owned_calls(scope):
        if before is not None and call.start_byte >= before:
            break
        name = resolution.qualified(call)
        if name in REAL_TIMERS:
            state = False
        elif ((name in FAKE_TIMERS or (clock and name in SET_SYSTEM_TIME)) and direct_setup(call, scope)) or (
            clock and _is_date_spy(call, name) and _direct_spy(call, scope)
        ):
            state = True
    return state


def timer_state(scope: Node, resolution: ScriptResolution, before: int | None = None) -> bool:
    return _scan_state(scope, resolution, before, clock=False)


def clock_state(scope: Node, resolution: ScriptResolution, before: int | None = None) -> bool:
    return _scan_state(scope, resolution, before, clock=True)


class TimerSetup:
    def __init__(self, parsed: ParsedFile, resolution: ScriptResolution) -> None:
        self.resolution = resolution
        self.suites: dict[Node, Node] = {}
        self.hooks = [
            (self.suite(call), body)
            for call, _, _ in calls_of(parsed, "call_expression")
            if (body := callback(call)) is not None
            and framework_call(call, HOOKS, resolution)
            and direct_setup(call, callback(self.suite(call)) or self.suite(call))
        ]
        self.states: dict[tuple[Node, bool], tuple[bool, bool]] = {}

    def suite(self, node: Node) -> Node:
        if node not in self.suites:
            self.suites[node] = next((h for h in ancestors(node) if is_suite(h, self.resolution)), node)
        return self.suites[node]

    def state(self, body: Node, *, clock: bool = False) -> tuple[bool, bool]:
        key = (body, clock)
        if key not in self.states:
            state_fn = clock_state if clock else timer_state
            self.states[key] = (
                state_fn(body, self.resolution),
                any(self.resolution.qualified(call) in REAL_TIMERS for call in owned_calls(body)),
            )
        return self.states[key]


def hooks_fake(test: Node, setup: TimerSetup, *, clock: bool = False) -> bool:
    owners = {setup.suite(test), *(h for h in ancestors(test) if is_suite(h, setup.resolution))}
    hooks = [body for owner, body in setup.hooks if owner in owners]
    return (
        bool(hooks)
        and any(setup.state(b, clock=clock)[0] for b in hooks)
        and not any(setup.state(b, clock=clock)[1] for b in hooks)
    )


def fake_at(call: Node, test: Node, resolution: ScriptResolution, *, setup: bool, clock: bool = False) -> bool:
    restored = any(
        resolution.qualified(item) in REAL_TIMERS and item.start_byte < call.start_byte for item in owned_calls(test)
    )
    state_fn = clock_state if clock else timer_state
    return state_fn(test, resolution, call.start_byte) or (setup and not restored)


def _is_faked(
    call: Node,
    test: Node,
    resolution: ScriptResolution,
    timer_setup: TimerSetup | None,
    setup_cache: dict[tuple[int, bool], bool],
    *,
    clock: bool = False,
) -> bool:
    if timer_setup is None:
        return False
    key = (test.id, clock)
    if key not in setup_cache:
        setup_cache[key] = hooks_fake(test, timer_setup, clock=clock)
    return fake_at(call, test, resolution, setup=setup_cache[key], clock=clock)


def _is_zero_arg_new_date(parsed: ParsedFile, node: Node) -> bool:
    if parsed.text_of(node.child_by_field_name("constructor")) != "Date":
        return False
    args = node.child_by_field_name("arguments")
    return args is None or args.named_child_count == 0


def _candidates(parsed: ParsedFile) -> Candidates:
    calls = [(call, callee) for call in parsed.nodes_of("call_expression") if (callee := callee_of(call)) in CALL_KINDS]
    if "Date" in parsed.text:
        calls.extend(
            (node, "new Date") for node in parsed.nodes_of("new_expression") if _is_zero_arg_new_date(parsed, node)
        )
    return calls


def candidate_calls(parsed: ParsedFile) -> Candidates:
    return parsed.shared(list, _candidates)


def _resolved_kind(call: Node, callee: str, resolution: ScriptResolution) -> str | None:
    if callee == "new Date":
        return "clock" if resolve("Date", call, resolution) == "Date" else None
    return CALL_KINDS.get(resolution.qualified(call))


def typescript_nondeterministic_calls(parsed: ParsedFile) -> list[tuple[Node, str, str]]:
    tests = script_tests(parsed)
    resolution, callbacks = tests.resolution, tests.callbacks
    if not callbacks or not (candidates := candidate_calls(parsed)):
        return []
    needs_setup = any(token in parsed.text for token in CLOCK_SETUP_TOKENS) and any(
        callee != "Math.random" for _, callee in candidates
    )
    timer_setup = TimerSetup(parsed, resolution) if needs_setup else None
    setup_cache: dict[tuple[int, bool], bool] = {}
    in_tests = (
        (test, call, callee)
        for test in callbacks
        for call, callee in candidates
        if test.start_byte <= call.start_byte and call.end_byte <= test.end_byte
    )
    return [
        (call, callee, kind)
        for test, call, callee in in_tests
        if (kind := _resolved_kind(call, callee, resolution)) is not None
        and not (
            kind in {"sleep", "clock"}
            and _is_faked(call, test, resolution, timer_setup, setup_cache, clock=kind == "clock")
        )
    ]
