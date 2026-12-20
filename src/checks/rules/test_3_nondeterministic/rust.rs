use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use memchr::memmem;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::rust_guards::{
    enclosing_function, is_bounded_polling_sleep, is_serialized_rust_call, is_single_sync_integration_test,
    is_zero_duration_sleep,
};
use super::{CHECK_ID, finding};
use crate::checks::definitions::FileVisitor;
use crate::checks::testing::{RustTestRanges, rust_test_scope_ranges};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::{ParsedFile, is_in_rust_test_scope, line_of};

pub(super) const RUST_KINDS: &[&str] = &["call_expression"];

const RUST_SLEEP_CALLS: &[&str] = &[
    "std::thread::sleep",
    "thread::sleep",
    "tokio::time::sleep",
    "async_std::task::sleep",
];
const RUST_ENV_WRITES: &[&str] = &[
    "std::env::set_var",
    "env::set_var",
    "std::env::remove_var",
    "env::remove_var",
];
const RUST_CWD_WRITES: &[&str] = &["std::env::set_current_dir", "env::set_current_dir"];
const RUST_MENTIONS: &[&str] = &["sleep", "set_var", "remove_var", "set_current_dir"];
const RUST_GLOBAL_STATE_FIX: &str =
    "pass configuration or paths explicitly, or serialize with a lock/serial_test and restore in a guard";

static RUST_MENTIONS_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(RUST_MENTIONS).ok());

fn has_mention(bytes: &[u8]) -> bool {
    RUST_MENTIONS_AC.as_ref().is_none_or(|ac| ac.is_match(bytes))
}

fn scope_has_mention(bytes: &[u8], scope: &RustTestRanges) -> bool {
    match scope {
        RustTestRanges::WholeFile | RustTestRanges::Fallback => true,
        RustTestRanges::Ranges(ranges) => ranges
            .iter()
            .any(|&(s, e)| has_mention(&bytes[s..e]) && memmem::find(&bytes[s..e], b"::").is_some()),
    }
}

fn global_state_kind(callee: &str) -> Option<&'static str> {
    if RUST_ENV_WRITES.contains(&callee) {
        Some("env")
    } else if RUST_CWD_WRITES.contains(&callee) {
        Some("cwd")
    } else {
        None
    }
}

fn rust_global_state_finding(parsed: &ParsedFile, node: Node<'_>, callee: &str) -> Finding {
    Finding::code(
        parsed.path.clone(),
        line_of(node),
        CHECK_ID,
        Severity::Warning,
        format!("test mutates process-global state through '{callee}()'; {RUST_GLOBAL_STATE_FIX}"),
    )
}

fn check_global_state(
    parsed: &ParsedFile,
    call: Node<'_>,
    callee: &str,
    single_integration: &mut Option<bool>,
    seen_state: &mut FxHashSet<(usize, &'static str)>,
) -> Option<Finding> {
    let kind = global_state_kind(callee)?;
    if !is_in_rust_test_scope(parsed, call) {
        return None;
    }
    let is_single = *single_integration.get_or_insert_with(|| is_single_sync_integration_test(parsed));
    if is_single || is_serialized_rust_call(parsed, call) {
        return None;
    }
    let owner = enclosing_function(call).map_or(0, |function| function.id());
    seen_state
        .insert((owner, kind))
        .then(|| rust_global_state_finding(parsed, call, callee))
}

fn inspect_rust_call(
    parsed: &ParsedFile,
    call: Node<'_>,
    single_integration: &mut Option<bool>,
    seen_state: &mut FxHashSet<(usize, &'static str)>,
) -> Option<Finding> {
    let func = call.child_by_field_name("function")?;
    let func_bytes = &parsed.bytes()[func.start_byte()..func.end_byte()];
    if memmem::find(func_bytes, b"::").is_none() || !has_mention(func_bytes) {
        return None;
    }
    let raw = callee_of(&parsed.text, call);
    let callee = raw.trim_start_matches("::");
    if RUST_SLEEP_CALLS.contains(&callee) {
        let exempt = !is_in_rust_test_scope(parsed, call)
            || is_zero_duration_sleep(parsed, call)
            || is_bounded_polling_sleep(parsed, call);
        return (!exempt).then(|| finding(parsed, call, callee, "sleep", false));
    }
    check_global_state(parsed, call, callee, single_integration, seen_state)
}

struct RustNondetVisitor {
    single_integration: Option<bool>,
    seen_state: FxHashSet<(usize, &'static str)>,
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for RustNondetVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, call: Node<'a>) {
        if let Some(item) = inspect_rust_call(parsed, call, &mut self.single_integration, &mut self.seen_state) {
            self.findings.push(item);
        }
    }

    fn finish(self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.findings);
    }
}

pub(super) fn start_rust<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let bytes = parsed.bytes();
    if memmem::find(bytes, b"::").is_none()
        || !has_mention(bytes)
        || (!parsed.is_test && memmem::find(bytes, b"test").is_none() && memmem::find(bytes, b"quickcheck").is_none())
    {
        return None;
    }
    let scope = rust_test_scope_ranges(parsed, false);
    if scope.is_empty() || !scope_has_mention(bytes, &scope) {
        return None;
    }
    Some(Box::new(RustNondetVisitor {
        single_integration: None,
        seen_state: FxHashSet::default(),
        findings: Vec::new(),
    }))
}
