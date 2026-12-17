//! Script timer and wall-clock analysis for TEST-3.
//!
//! Port of `pristine/checks/testing/nondeterministic_tests/typescript.py`.

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::script_scopes::{ScriptResolution, ScriptTests, callback, framework_call, owned_calls, script_tests};
use crate::syntax::ParsedFile;
use crate::syntax::calls::{callee_of, calls_of};
use crate::syntax::python_scopes::ancestors;

const FAKE_TIMERS: &[&str] = &[
    "vi.useFakeTimers",
    "jest.useFakeTimers",
    "vitest.vi.useFakeTimers",
    "@jest/globals.jest.useFakeTimers",
];
const REAL_TIMERS: &[&str] = &[
    "vi.useRealTimers",
    "jest.useRealTimers",
    "vitest.vi.useRealTimers",
    "@jest/globals.jest.useRealTimers",
];
const SET_SYSTEM_TIME: &[&str] = &[
    "vi.setSystemTime",
    "jest.setSystemTime",
    "vitest.vi.setSystemTime",
    "@jest/globals.jest.setSystemTime",
];
const SPY_ON: &[&str] = &["vi.spyOn", "jest.spyOn", "vitest.vi.spyOn", "@jest/globals.jest.spyOn"];
const HOOKS: &[&str] = &["beforeEach", "beforeAll"];
const SUITES: &[&str] = &["describe"];
const CLOCK_SETUP_TOKENS: &[&str] = &["useFakeTimers", "setSystemTime", "spyOn"];

fn call_kind(callee: &str) -> Option<&'static str> {
    match callee {
        "Math.random" => Some("random"),
        "setTimeout" => Some("sleep"),
        "Date.now" => Some("clock"),
        _ => None,
    }
}

fn is_zero_arg_new_date(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if parsed.text_of(node.child_by_field_name("constructor")) != Some("Date") {
        return false;
    }
    node.child_by_field_name("arguments")
        .is_none_or(|arguments| arguments.named_child_count() == 0)
}

pub fn candidate_calls<'a>(parsed: &'a ParsedFile) -> Vec<(Node<'a>, &'static str)> {
    let mut calls: Vec<(Node<'_>, &'static str)> = parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter_map(|call| {
            let callee = callee_of(&parsed.text, call);
            call_kind(&callee).map(|kind| (call, kind))
        })
        .map(|(call, kind)| {
            let callee = match kind {
                "random" => "Math.random",
                "sleep" => "setTimeout",
                _ => "Date.now",
            };
            (call, callee)
        })
        .collect();
    if parsed.text.contains("Date") {
        calls.extend(
            parsed
                .nodes_of(&["new_expression"])
                .into_iter()
                .filter(|node| is_zero_arg_new_date(parsed, *node))
                .map(|node| (node, "new Date")),
        );
    }
    calls
}

fn resolved_kind(
    parsed: &ParsedFile,
    resolution: &mut ScriptResolution,
    call: Node<'_>,
    callee: &str,
) -> Option<&'static str> {
    if callee == "new Date" {
        return (resolution.resolve(parsed, "Date", call).as_deref() == Some("Date")).then_some("clock");
    }
    call_kind(&resolution.qualified(parsed, call))
}

fn is_suite(parsed: &ParsedFile, resolution: &mut ScriptResolution, holder: Node<'_>) -> bool {
    holder.kind() == "program"
        || (holder.kind() == "call_expression" && framework_call(parsed, resolution, holder, SUITES))
}

fn direct_setup(call: Node<'_>, owner: Node<'_>) -> bool {
    for holder in ancestors(call) {
        if holder.id() == owner.id() {
            return true;
        }
        if !matches!(
            holder.kind(),
            "expression_statement" | "statement_block" | "await_expression"
        ) {
            return false;
        }
    }
    false
}

fn is_date_spy(parsed: &ParsedFile, call: Node<'_>, name: &str) -> bool {
    if !SPY_ON.contains(&name) {
        return false;
    }
    call.child_by_field_name("arguments").is_some_and(|arguments| {
        arguments.named_child_count() > 0
            && arguments
                .named_child(0)
                .is_some_and(|first| parsed.node_text(first) == "Date")
    })
}

fn direct_spy(call: Node<'_>, owner: Node<'_>) -> bool {
    let mut node = call;
    while let Some(parent) = node.parent() {
        if parent.kind() != "member_expression"
            || parent
                .child_by_field_name("object")
                .is_none_or(|object| object.id() != node.id())
        {
            break;
        }
        let Some(grandparent) = parent.parent() else {
            break;
        };
        if grandparent.kind() != "call_expression"
            || grandparent
                .child_by_field_name("function")
                .is_none_or(|function| function.id() != parent.id())
        {
            break;
        }
        node = grandparent;
    }
    direct_setup(node, owner)
}

fn scan_state(
    parsed: &ParsedFile,
    resolution: &mut ScriptResolution,
    scope: Node<'_>,
    before: Option<usize>,
    clock: bool,
) -> bool {
    let mut state = false;
    for call in owned_calls(scope) {
        if before.is_some_and(|limit| call.start_byte() >= limit) {
            break;
        }
        let name = resolution.qualified(parsed, call);
        let name = name.as_str();
        if REAL_TIMERS.contains(&name) {
            state = false;
        } else if ((FAKE_TIMERS.contains(&name) || (clock && SET_SYSTEM_TIME.contains(&name)))
            && direct_setup(call, scope))
            || (clock && is_date_spy(parsed, call, name) && direct_spy(call, scope))
        {
            state = true;
        }
    }
    state
}

struct TimerSetup<'a> {
    hooks: Vec<(Node<'a>, Node<'a>)>,
    suites: FxHashMap<usize, Node<'a>>,
    states: FxHashMap<(usize, bool), (bool, bool)>,
}

impl<'a> TimerSetup<'a> {
    fn new(parsed: &'a ParsedFile, resolution: &mut ScriptResolution) -> Self {
        let mut hooks = Vec::new();
        for (call, _, _) in calls_of(parsed, "call_expression") {
            let Some(body) = callback(call) else {
                continue;
            };
            if !framework_call(parsed, resolution, call, HOOKS) {
                continue;
            }
            let suite = Self::suite(parsed, resolution, call);
            let owner = callback(suite).unwrap_or(suite);
            if direct_setup(call, owner) {
                hooks.push((suite, body));
            }
        }
        Self {
            hooks,
            suites: FxHashMap::default(),
            states: FxHashMap::default(),
        }
    }

    fn suite(parsed: &ParsedFile, resolution: &mut ScriptResolution, node: Node<'a>) -> Node<'a> {
        ancestors(node)
            .into_iter()
            .find(|holder| is_suite(parsed, resolution, *holder))
            .unwrap_or(node)
    }

    fn suite_of(&mut self, parsed: &ParsedFile, resolution: &mut ScriptResolution, node: Node<'a>) -> Node<'a> {
        if let Some(found) = self.suites.get(&node.id()) {
            return *found;
        }
        let found = Self::suite(parsed, resolution, node);
        self.suites.insert(node.id(), found);
        found
    }

    fn state(
        &mut self,
        parsed: &ParsedFile,
        resolution: &mut ScriptResolution,
        body: Node<'a>,
        clock: bool,
    ) -> (bool, bool) {
        let key = (body.id(), clock);
        if let Some(found) = self.states.get(&key) {
            return *found;
        }
        let state = scan_state(parsed, resolution, body, None, clock);
        let restored = owned_calls(body).into_iter().any(|call| {
            let name = resolution.qualified(parsed, call);
            REAL_TIMERS.contains(&name.as_str())
        });
        let value = (state, restored);
        self.states.insert(key, value);
        value
    }
}

fn hooks_fake<'a>(
    parsed: &ParsedFile,
    resolution: &mut ScriptResolution,
    test: Node<'a>,
    setup: &mut TimerSetup<'a>,
    clock: bool,
) -> bool {
    let mut owners: FxHashSet<usize> = FxHashSet::default();
    owners.insert(setup.suite_of(parsed, resolution, test).id());
    for holder in ancestors(test) {
        if is_suite(parsed, resolution, holder) {
            owners.insert(holder.id());
        }
    }
    let hooks: Vec<Node<'_>> = setup
        .hooks
        .iter()
        .filter(|(owner, _)| owners.contains(&owner.id()))
        .map(|(_, body)| *body)
        .collect();
    if hooks.is_empty() {
        return false;
    }
    let mut has_fake = false;
    let mut has_real = false;
    for body in hooks {
        let (fake, real) = setup.state(parsed, resolution, body, clock);
        has_fake |= fake;
        has_real |= real;
    }
    has_fake && !has_real
}

fn fake_at(
    parsed: &ParsedFile,
    resolution: &mut ScriptResolution,
    call: Node<'_>,
    test: Node<'_>,
    setup: bool,
    clock: bool,
) -> bool {
    let restored = owned_calls(test).into_iter().any(|item| {
        let name = resolution.qualified(parsed, item);
        REAL_TIMERS.contains(&name.as_str()) && item.start_byte() < call.start_byte()
    });
    scan_state(parsed, resolution, test, Some(call.start_byte()), clock) || (setup && !restored)
}

fn is_faked<'a>(
    parsed: &ParsedFile,
    resolution: &mut ScriptResolution,
    call: Node<'a>,
    test: Node<'a>,
    setup: Option<&mut TimerSetup<'a>>,
    cache: &mut FxHashMap<(usize, bool), bool>,
    clock: bool,
) -> bool {
    let Some(setup) = setup else {
        return false;
    };
    let key = (test.id(), clock);
    let hooks = if let Some(found) = cache.get(&key) {
        *found
    } else {
        let found = hooks_fake(parsed, resolution, test, setup, clock);
        cache.insert(key, found);
        found
    };
    fake_at(parsed, resolution, call, test, hooks, clock)
}

fn needs_setup(parsed: &ParsedFile, candidates: &[(Node<'_>, &'static str)]) -> bool {
    CLOCK_SETUP_TOKENS.iter().any(|token| parsed.text.contains(token))
        && candidates.iter().any(|(_, callee)| *callee != "Math.random")
}

pub fn nondeterministic_calls<'a>(
    parsed: &'a ParsedFile,
    candidates: &[(Node<'a>, &'static str)],
) -> Vec<(Node<'a>, &'static str, &'static str)> {
    let ScriptTests {
        mut resolution,
        callbacks,
    } = script_tests(parsed);
    if callbacks.is_empty() || candidates.is_empty() {
        return Vec::new();
    }
    let mut timer_setup = needs_setup(parsed, candidates).then(|| TimerSetup::new(parsed, &mut resolution));
    let mut setup_cache: FxHashMap<(usize, bool), bool> = FxHashMap::default();
    let mut found = Vec::new();
    for test in &callbacks {
        for (call, callee) in candidates {
            if !(test.start_byte() <= call.start_byte() && call.end_byte() <= test.end_byte()) {
                continue;
            }
            let Some(kind) = resolved_kind(parsed, &mut resolution, *call, callee) else {
                continue;
            };
            if matches!(kind, "sleep" | "clock")
                && is_faked(
                    parsed,
                    &mut resolution,
                    *call,
                    *test,
                    timer_setup.as_mut(),
                    &mut setup_cache,
                    kind == "clock",
                )
            {
                continue;
            }
            found.push((*call, *callee, kind));
        }
    }
    found
}
