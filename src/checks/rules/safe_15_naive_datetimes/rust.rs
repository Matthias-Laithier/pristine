use tree_sitter::Node;

use super::CHECK_ID;
use crate::checks::core::values::finding;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::compact_str;
use crate::syntax::is_in_rust_test_scope;
use crate::syntax::{ParsedFile, line_of};

const LOCAL_NOW: &[&str] = &["Local::now", "chrono::Local::now"];
const NAIVE_CONSTRUCTORS: &[&str] = &[
    "NaiveDateTime::new",
    "chrono::NaiveDateTime::new",
    "PrimitiveDateTime::new",
    "time::PrimitiveDateTime::new",
];
const NAIVE_METHODS: &[&str] = &["naive_utc", "naive_local"];
const TIMEZONE_ATTACH_METHODS: &[&str] = &["assume_utc", "assume_offset", "fixed_offset", "and_utc"];
const UTC_FIX: &str = "use Utc::now()";
const TIME_FIX: &str = "use OffsetDateTime::now_utc()";

fn in_test_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if is_in_rust_test_scope(parsed, node) {
        return true;
    }
    std::iter::successors(Some(node), |current| current.parent()).any(|ancestor| {
        ancestor.kind() == "mod_item" && parsed.text_of(ancestor.child_by_field_name("name")) == Some("tests")
    })
}

fn inside_naive_conversion(parsed: &ParsedFile, call: Node<'_>) -> bool {
    std::iter::successors(call.parent(), |current| current.parent()).any(|ancestor| {
        ancestor.kind() == "field_expression"
            && ancestor
                .child_by_field_name("field")
                .is_some_and(|field| NAIVE_METHODS.contains(&parsed.node_text(field)))
    })
}

fn constructor_fix(callee: &str) -> &'static str {
    if callee.contains("PrimitiveDateTime") {
        TIME_FIX
    } else {
        UTC_FIX
    }
}

fn naive_call(parsed: &ParsedFile, call: Node<'_>) -> Option<(String, &'static str)> {
    let function = call.child_by_field_name("function")?;
    let callee = compact_str(parsed.node_text(function)).into_owned();
    let normalized = callee.trim_start_matches("::");
    let fix = if function.kind() == "field_expression"
        && function
            .child_by_field_name("field")
            .is_some_and(|field| NAIVE_METHODS.contains(&parsed.node_text(field)))
    {
        Some(UTC_FIX)
    } else if NAIVE_CONSTRUCTORS.contains(&normalized) {
        Some(constructor_fix(normalized))
    } else if LOCAL_NOW.contains(&normalized) && !inside_naive_conversion(parsed, call) {
        Some(UTC_FIX)
    } else {
        None
    };
    fix.map(|fix| (callee, fix))
}

fn immediately_attaches_timezone(parsed: &ParsedFile, call: Node<'_>) -> bool {
    call.parent()
        .filter(|parent| parent.kind() == "field_expression")
        .and_then(|parent| parent.child_by_field_name("field"))
        .is_some_and(|field| TIMEZONE_ATTACH_METHODS.contains(&parsed.node_text(field)))
}

fn call_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    if immediately_attaches_timezone(parsed, call) {
        return None;
    }
    let (callee, fix) = naive_call(parsed, call)?;
    let message = format!("'{callee}()' creates a naive datetime for an instant; {fix}");
    Some(finding(parsed, line_of(call), CHECK_ID, Severity::Error, message))
}

fn may_have_naive_rust_call(text: &str) -> bool {
    text.contains("naive_utc")
        || text.contains("naive_local")
        || (text.contains("Local") && text.contains("now"))
        || ((text.contains("NaiveDateTime") || text.contains("PrimitiveDateTime")) && text.contains("new"))
}

pub(super) fn rust_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test || !may_have_naive_rust_call(&parsed.text) {
        return Vec::new();
    }
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter(|call| !in_test_scope(parsed, *call))
        .filter_map(|call| call_finding(parsed, call))
        .collect()
}
