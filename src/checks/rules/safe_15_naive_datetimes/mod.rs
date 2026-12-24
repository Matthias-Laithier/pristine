#[cfg(test)]
mod python_tests;
mod rust;
#[cfg(test)]
mod tests;

use tree_sitter::Node;

use crate::checks::core::values::{finding, scope_of};
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::{BoundedCall, calls_of};
use crate::syntax::parsing::typed_subtree_nodes;
use crate::syntax::python_calls::{has_bound, qualified_callee};
use crate::syntax::{Language, ParsedFile, line_of, node_text};

pub const CHECK_ID: &str = "SAFE-15";
pub const NOW_FIX: &str = "use datetime.now(UTC)";
pub const TIMESTAMP_FIX: &str = "use datetime.fromtimestamp(timestamp, UTC)";
pub const LOCAL_RESULT_USES: &[&str] = &[
    "astimezone",
    "date",
    "timestamp",
    "strftime",
    "year",
    "month",
    "day",
    "weekday",
    "isoweekday",
    "hour",
    "minute",
];
pub const SCOPE_KINDS: &[&str] = &["function_definition", "module"];
pub const PASS_THROUGH_KINDS: &[&str] = &["parenthesized_expression", "binary_operator"];
pub const NAIVE_CALLS: &[(&str, BoundedCall, bool)] = &[
    ("datetime.datetime.now", call_spec(Some(0), NOW_FIX), true),
    ("datetime.datetime.today", call_spec(None, NOW_FIX), true),
    ("datetime.datetime.utcnow", call_spec(None, NOW_FIX), false),
    (
        "datetime.datetime.fromtimestamp",
        call_spec(Some(1), TIMESTAMP_FIX),
        true,
    ),
    (
        "datetime.datetime.utcfromtimestamp",
        call_spec(None, TIMESTAMP_FIX),
        false,
    ),
];
pub const SUMMARY: &str = concat!(
    "Python naive datetimes for instants: datetime.utcnow, utcfromtimestamp, today, and now or fromtimestamp ",
    "without a timezone. Rust chrono/time naive or host-local datetimes are also flagged; use timezone-aware UTC ",
    "values instead. date.today, NaiveDate, JS/TS Date, Utc::now, and OffsetDateTime::now_utc are allowed."
);
pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Naive Datetimes",
    summary: SUMMARY,
    languages: CheckLanguages::PythonAndRust,
    run,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/time.rs",
    "fn stamp() -> chrono::DateTime<chrono::Local> {\n    chrono::Local::now()\n}\n",
));

const fn call_spec(position: Option<usize>, fix: &'static str) -> BoundedCall {
    BoundedCall {
        bound: "tz",
        position,
        severity: Severity::Error,
        fix,
    }
}

fn attribute_use<'a>(text: &'a str, value: Node<'a>) -> Option<&'a str> {
    let holder = std::iter::successors(value.parent(), |current| current.parent())
        .find(|current| !PASS_THROUGH_KINDS.contains(&current.kind()))?;
    holder
        .child_by_field_name("attribute")
        .map(|attribute| node_text(text, attribute))
}

fn assigned_uses<'a>(text: &'a str, scope: Node<'a>, target: Node<'a>) -> impl Iterator<Item = Option<&'a str>> {
    let target_text = node_text(text, target);
    typed_subtree_nodes(scope, &["identifier"])
        .into_iter()
        .filter(move |node| node.id() != target.id())
        .filter(move |node| node_text(text, *node) == target_text)
        .filter(|node| {
            !node
                .parent()
                .and_then(|parent| parent.child_by_field_name("attribute"))
                .is_some_and(|attribute| attribute.id() == node.id())
        })
        .map(move |node| attribute_use(text, node))
}

fn is_local_result(attribute: Option<&str>) -> bool {
    attribute.is_some_and(|attribute| LOCAL_RESULT_USES.contains(&attribute))
}

fn is_local_time_use(parsed: &ParsedFile, call: Node<'_>, local_results: bool) -> bool {
    if !local_results {
        return false;
    }
    let text = parsed.text.as_str();
    let target = call
        .parent()
        .filter(|parent| parent.kind() == "assignment")
        .and_then(|assignment| assignment.child_by_field_name("left"))
        .filter(|target| target.kind() == "identifier");
    let Some(target) = target else {
        return is_local_result(attribute_use(text, call));
    };
    let scope = scope_of(call, SCOPE_KINDS).unwrap_or(call);
    let mut uses = assigned_uses(text, scope, target).peekable();
    if uses.peek().is_none() {
        return is_local_result(attribute_use(text, call));
    }
    uses.all(is_local_result)
}

pub fn run(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language == Language::Rust {
        return rust::rust_findings(parsed);
    }
    let text = parsed.text.as_str();
    if parsed.language != Language::Python
        || !text.contains("datetime")
        || !(text.contains("now") || text.contains("today") || text.contains("fromtimestamp"))
    {
        return Vec::new();
    }
    let bindings = parsed.import_bindings();
    calls_of(parsed, "call")
        .into_iter()
        .filter_map(|(node, callee, arguments)| {
            let qualified = qualified_callee(callee.as_ref(), &bindings)?;
            let (call, local_results) = NAIVE_CALLS
                .iter()
                .find_map(|(name, call, local)| (*name == qualified).then_some((call, *local)))?;
            if has_bound(parsed.text.as_str(), &arguments, call) || is_local_time_use(parsed, node, local_results) {
                return None;
            }
            let message = format!("'{callee}()' creates a naive datetime for an instant; {}", call.fix);
            Some(finding(parsed, line_of(node), CHECK_ID, call.severity, message))
        })
        .collect()
}
