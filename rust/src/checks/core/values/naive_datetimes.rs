//! SAFE-15: naive datetimes for instants.

use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::{BoundedCall, calls_of};
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_calls::{has_bound, qualified_callee};
use crate::syntax::python_scopes::ancestors;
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
pub const LOCAL_TIME_CALLS: &[&str] = &[
    "datetime.datetime.now",
    "datetime.datetime.today",
    "datetime.datetime.fromtimestamp",
];
pub const NAIVE_CALLS: &[(&str, BoundedCall)] = &[
    (
        "datetime.datetime.now",
        BoundedCall {
            bound: "tz",
            position: Some(0),
            severity: Severity::Error,
            fix: NOW_FIX,
        },
    ),
    (
        "datetime.datetime.today",
        BoundedCall {
            bound: "tz",
            position: None,
            severity: Severity::Error,
            fix: NOW_FIX,
        },
    ),
    (
        "datetime.datetime.utcnow",
        BoundedCall {
            bound: "tz",
            position: None,
            severity: Severity::Error,
            fix: NOW_FIX,
        },
    ),
    (
        "datetime.datetime.fromtimestamp",
        BoundedCall {
            bound: "tz",
            position: Some(1),
            severity: Severity::Error,
            fix: TIMESTAMP_FIX,
        },
    ),
    (
        "datetime.datetime.utcfromtimestamp",
        BoundedCall {
            bound: "tz",
            position: None,
            severity: Severity::Error,
            fix: TIMESTAMP_FIX,
        },
    ),
];

pub const SUMMARY: &str = "Python naive datetimes for instants: datetime.utcnow, utcfromtimestamp, today, and now or fromtimestamp without a timezone. date.today is allowed. JS/TS Date already represents an instant, so this Python-specific check is inapplicable there.";

fn naive_call(qualified: &str) -> Option<&'static BoundedCall> {
    NAIVE_CALLS
        .iter()
        .find_map(|(name, call)| (*name == qualified).then_some(call))
}

fn attribute_use<'a>(text: &'a str, value: Node<'a>) -> Option<&'a str> {
    let mut holder = value.parent();
    while let Some(current) = holder {
        if !PASS_THROUGH_KINDS.contains(&current.kind()) {
            break;
        }
        holder = current.parent();
    }
    holder?
        .child_by_field_name("attribute")
        .map(|attribute| node_text(text, attribute))
}

fn is_local_time_use(parsed: &ParsedFile, call: Node<'_>, qualified: &str) -> bool {
    if !LOCAL_TIME_CALLS.contains(&qualified) {
        return false;
    }
    let text = parsed.text.as_str();
    let target = call
        .parent()
        .filter(|parent| parent.kind() == "assignment")
        .and_then(|assignment| assignment.child_by_field_name("left"));
    let target = target.filter(|target| target.kind() == "identifier");
    let Some(target) = target else {
        return attribute_use(text, call).is_some_and(|attribute| LOCAL_RESULT_USES.contains(&attribute));
    };
    let scope = ancestors(call)
        .into_iter()
        .find(|ancestor| SCOPE_KINDS.contains(&ancestor.kind()))
        .unwrap_or(call);
    let target_text = node_text(text, target);
    let mut uses = Vec::new();
    for node in subtree_nodes(scope) {
        if node.kind() != "identifier" || node.id() == target.id() || node_text(text, node) != target_text {
            continue;
        }
        if node
            .parent()
            .and_then(|parent| parent.child_by_field_name("attribute"))
            .is_some_and(|attribute| attribute.id() == node.id())
        {
            continue;
        }
        uses.push(attribute_use(text, node));
    }
    if uses.is_empty() {
        uses.push(attribute_use(text, call));
    }
    uses.into_iter()
        .all(|use_| use_.is_some_and(|attribute| LOCAL_RESULT_USES.contains(&attribute)))
}

pub fn check_naive_datetimes(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python {
        return Vec::new();
    }
    let bindings = parsed.import_bindings();
    let mut findings = Vec::new();
    for (node, callee, arguments) in calls_of(parsed, "call") {
        let Some(qualified) = qualified_callee(callee.as_ref(), &bindings) else {
            continue;
        };
        let Some(call) = naive_call(&qualified) else {
            continue;
        };
        if has_bound(parsed.text.as_str(), &arguments, call) || is_local_time_use(parsed, node, &qualified) {
            continue;
        }
        findings.push(Finding::code(
            parsed.path.clone(),
            line_of(node),
            CHECK_ID,
            call.severity,
            format!("'{callee}()' creates a naive datetime for an instant; {}", call.fix),
        ));
    }
    findings
}

pub fn run(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language == Language::Python && parsed.text.contains("datetime") {
        check_naive_datetimes(parsed)
    } else {
        Vec::new()
    }
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Naive Datetimes",
    summary: SUMMARY,
    languages: CheckLanguages::PythonOnly,
    run,
};
