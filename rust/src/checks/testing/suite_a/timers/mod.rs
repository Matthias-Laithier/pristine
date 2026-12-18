use crate::checks::testing::suite_a::script_scopes::{ScriptResolution, ScriptTests, owned_calls, script_tests};
use crate::syntax::ParsedFile;
use crate::syntax::calls::callee_of;
use crate::syntax::python_scopes::ancestors;
use tree_sitter::Node;
mod setup;
use setup::TimerProbe;
pub const CLOCK_SETUP_TOKENS: &[&str] = &["useFakeTimers", "setSystemTime", "spyOn"];
pub const HOOKS: &[&str] = &["beforeEach", "beforeAll"];
pub const SUITES: &[&str] = &["describe"];
fn framework_method(name: &str, method: &str) -> bool {
    name.strip_suffix(method)
        .and_then(|prefix| prefix.strip_suffix('.'))
        .is_some_and(|head| matches!(head, "vi" | "jest" | "vitest.vi" | "@jest/globals.jest"))
}
pub(super) fn call_kind(callee: &str) -> Option<(&'static str, &'static str)> {
    match callee {
        "Math.random" => Some(("random", "Math.random")),
        "setTimeout" => Some(("sleep", "setTimeout")),
        "Date.now" => Some(("clock", "Date.now")),
        _ => None,
    }
}
pub(super) fn is_zero_arg_new_date(parsed: &ParsedFile, node: Node<'_>) -> bool {
    parsed.text_of(node.child_by_field_name("constructor")) == Some("Date")
        && node
            .child_by_field_name("arguments")
            .is_none_or(|arguments| arguments.named_child_count() == 0)
}
pub fn candidate_calls<'a>(parsed: &'a ParsedFile) -> Vec<(Node<'a>, &'static str)> {
    let mut calls: Vec<(Node<'a>, &'static str)> = parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter_map(|call| call_kind(&callee_of(&parsed.text, call)).map(|(_, callee)| (call, callee)))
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
    let mut probe = TimerProbe::new(parsed, candidates, &mut resolution);
    let mut found = Vec::new();
    for test in &callbacks {
        let in_test: Vec<(Node<'a>, &'static str, &'static str)> = candidates
            .iter()
            .filter_map(|(call, callee)| {
                let kind = within_test(parsed, &mut resolution, (*call, *test), callee, &mut probe)?;
                Some((*call, *callee, kind))
            })
            .collect();
        found.extend(in_test);
    }
    found
}
fn within_test<'a>(
    parsed: &ParsedFile,
    resolution: &mut ScriptResolution,
    nodes: (Node<'a>, Node<'a>),
    callee: &str,
    probe: &mut TimerProbe<'a>,
) -> Option<&'static str> {
    let (call, test) = nodes;
    if !(test.start_byte() <= call.start_byte() && call.end_byte() <= test.end_byte()) {
        return None;
    }
    let kind = if callee == "new Date" {
        (resolution.resolve(parsed, "Date", call).as_deref() == Some("Date")).then_some("clock")
    } else {
        call_kind(&resolution.qualified(parsed, call)).map(|(kind, _)| kind)
    }?;
    if matches!(kind, "sleep" | "clock") && probe.settles(parsed, resolution, call, test, kind == "clock") {
        return None;
    }
    Some(kind)
}
fn needs_setup(parsed: &ParsedFile, candidates: &[(Node<'_>, &'static str)]) -> bool {
    CLOCK_SETUP_TOKENS.iter().any(|token| parsed.text.contains(token))
        && candidates.iter().any(|(_, callee)| *callee != "Math.random")
}
pub(super) fn direct_setup(call: Node<'_>, owner: Node<'_>) -> bool {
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
    if !framework_method(name, "spyOn") {
        return false;
    }
    call.child_by_field_name("arguments").is_some_and(|arguments| {
        arguments
            .named_child(0)
            .is_some_and(|first| parsed.node_text(first) == "Date")
    })
}
fn member_call_parent<'a>(node: Node<'a>) -> Option<Node<'a>> {
    let parent = node.parent().filter(|parent| parent.kind() == "member_expression")?;
    if parent.child_by_field_name("object")?.id() != node.id() {
        return None;
    }
    parent.parent().filter(|call| {
        call.kind() == "call_expression"
            && call
                .child_by_field_name("function")
                .is_some_and(|function| function.id() == parent.id())
    })
}
fn chased_call<'a>(mut node: Node<'a>) -> Node<'a> {
    while let Some(parent) = member_call_parent(node) {
        node = parent;
    }
    node
}
pub(super) fn scan_state(
    parsed: &ParsedFile,
    resolution: &mut ScriptResolution,
    scope: Node<'_>,
    before: Option<usize>,
    clock: bool,
) -> bool {
    let mut state = false;
    for call in owned_calls(scope) {
        if let Some(limit) = before
            && call.start_byte() >= limit
        {
            break;
        }
        state = state_after(parsed, resolution, call, scope, clock).unwrap_or(state);
    }
    state
}
fn state_after(
    parsed: &ParsedFile,
    resolution: &mut ScriptResolution,
    call: Node<'_>,
    scope: Node<'_>,
    clock: bool,
) -> Option<bool> {
    let qualified = resolution.qualified(parsed, call);
    let name = qualified.as_str();
    if framework_method(name, "useRealTimers") {
        return Some(false);
    }
    let faked = (framework_method(name, "useFakeTimers") || (clock && framework_method(name, "setSystemTime")))
        && direct_setup(call, scope);
    (faked || (clock && is_date_spy(parsed, call, name) && direct_setup(chased_call(call), scope))).then_some(true)
}
pub(super) fn real_timers_before(
    parsed: &ParsedFile,
    resolution: &mut ScriptResolution,
    body: Node<'_>,
    before: Option<usize>,
) -> bool {
    owned_calls(body).into_iter().any(|item| {
        let name = resolution.qualified(parsed, item);
        framework_method(&name, "useRealTimers") && before.is_none_or(|limit| item.start_byte() < limit)
    })
}
