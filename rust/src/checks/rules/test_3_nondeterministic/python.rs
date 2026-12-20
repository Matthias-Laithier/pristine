use super::{CLOCK_TARGET, finding, qualified_calls, raw_calls};
use crate::clients::syntax::import_bindings;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::python_scopes::{ancestors, enclosing_functions};
use rustc_hash::FxHashMap;
use tree_sitter::Node;
const SLEEP_CALLS: &[&str] = &["time.sleep", "asyncio.sleep"];
const WALL_CLOCK_CALLS: &[&str] = &[
    "datetime.datetime.now",
    "datetime.datetime.today",
    "datetime.date.today",
];
const SEEDING_CALLS: &[&str] = &["random.seed", "random.Random"];
const UNSEEDED_EXEMPT: &[&str] = &[
    "random.seed",
    "random.Random",
    "random.SystemRandom",
    "random.getstate",
    "random.setstate",
];
const PATCH_CALLEES: &[&str] = &["patch", "patch.object", "monkeypatch.setattr"];
const CLOCK_FREEZE_NAMES: &[&str] = &["freezegun", "freeze_time", "time_machine"];
const LOOP_KINDS: &[&str] = &["while_statement", "for_statement"];
const SLEEP: &str = "sleep";
const CLOCK: &str = "clock";
const RANDOM: &str = "random";
const ZERO_DELAY: &str = "(0)";
#[derive(Clone, Copy)]
struct CallState {
    seeded: bool,
    sleep_patched: bool,
    clock_frozen: bool,
}
fn patched_arguments(parsed: &ParsedFile, node: Node<'_>, callee: &str) -> Option<String> {
    let patch = PATCH_CALLEES.contains(&callee) || callee.ends_with(".patch") || callee.ends_with(".patch.object");
    if !patch {
        return None;
    }
    node.child_by_field_name("arguments")
        .map(|arguments| parsed.node_text(arguments).to_string())
}
fn is_sleep_patched(parsed: &ParsedFile, raw_calls: &[(Node<'_>, String)]) -> bool {
    raw_calls
        .iter()
        .any(|(node, callee)| patched_arguments(parsed, *node, callee).is_some_and(|text| text.contains("sleep")))
}
fn call_freezes_clock(parsed: &ParsedFile, node: Node<'_>, callee: &str) -> bool {
    CLOCK_FREEZE_NAMES.contains(&callee.rsplit('.').next().unwrap_or(""))
        || patched_arguments(parsed, node, callee)
            .is_some_and(|text| CLOCK_TARGET.as_ref().is_some_and(|pattern| pattern.is_match(&text)))
}
fn is_clock_frozen(
    parsed: &ParsedFile,
    bindings: &FxHashMap<String, String>,
    raw_calls: &[(Node<'_>, String)],
) -> bool {
    bindings.values().any(|target| {
        let head = target.split('.').next().unwrap_or("");
        let tail = target.rsplit('.').next().unwrap_or("");
        CLOCK_FREEZE_NAMES.contains(&head) || CLOCK_FREEZE_NAMES.contains(&tail)
    }) || raw_calls
        .iter()
        .any(|(node, callee)| call_freezes_clock(parsed, *node, callee))
}
fn is_seeded(calls: &[(Node<'_>, String, String)]) -> bool {
    calls.iter().any(|(node, _, qualified)| {
        SEEDING_CALLS.contains(&qualified.as_str())
            && node
                .child_by_field_name("arguments")
                .is_some_and(|arguments| arguments.named_child_count() > 0)
    })
}
fn kind_of(qualified: &str, state: CallState) -> Option<&'static str> {
    if SLEEP_CALLS.contains(&qualified) {
        return Some(SLEEP);
    }
    if WALL_CLOCK_CALLS.contains(&qualified) && !state.clock_frozen {
        return Some(CLOCK);
    }
    let unseeded_random = qualified.split('.').next() == Some(RANDOM)
        && !qualified.contains('(')
        && !state.seeded
        && !UNSEEDED_EXEMPT.contains(&qualified);
    unseeded_random.then_some(RANDOM)
}
fn is_tolerated_sleep(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(function) = enclosing_functions(call).into_iter().next() else {
        return true;
    };
    let name = parsed.text_of(function.child_by_field_name("name")).unwrap_or("");
    if !name.starts_with("test") || parsed.text_of(call.child_by_field_name("arguments")) == Some(ZERO_DELAY) {
        return true;
    }
    ancestors(call)
        .into_iter()
        .take_while(|holder| holder.id() != function.id())
        .any(|holder| LOOP_KINDS.contains(&holder.kind()))
}
fn in_test_function(parsed: &ParsedFile, call: Node<'_>) -> bool {
    enclosing_functions(call)
        .into_iter()
        .next()
        .and_then(|function| function.child_by_field_name("name"))
        .is_some_and(|name| parsed.node_text(name).starts_with("test"))
}
fn reported(parsed: &ParsedFile, node: Node<'_>, callee: &str, qualified: &str, state: CallState) -> Option<Finding> {
    let kind = kind_of(qualified, state)?;
    if kind == SLEEP && (state.sleep_patched || is_tolerated_sleep(parsed, node)) {
        return None;
    }
    if kind == CLOCK && !in_test_function(parsed, node) {
        return None;
    }
    Some(finding(parsed, node, callee, kind, false))
}
pub(super) fn python_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let bindings = import_bindings(parsed);
    let raw = raw_calls(parsed);
    let calls = qualified_calls(parsed, &bindings, &raw);
    let state = CallState {
        seeded: is_seeded(&calls),
        sleep_patched: is_sleep_patched(parsed, &raw),
        clock_frozen: is_clock_frozen(parsed, &bindings, &raw),
    };
    calls
        .iter()
        .filter_map(|(node, callee, qualified)| reported(parsed, *node, callee, qualified, state))
        .collect()
}
