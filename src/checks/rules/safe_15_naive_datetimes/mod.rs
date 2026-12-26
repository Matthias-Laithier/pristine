mod python;
#[cfg(test)]
mod python_tests;
mod rust;
#[cfg(test)]
mod tests;

use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::BoundedCall;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{Language, ParsedFile};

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
pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Naive Datetimes",
        summary: SUMMARY,
        languages: CheckLanguages::PythonAndRust,
        run,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Python => &["call"],
        Language::Rust => &["call_expression"],
        _ => &[],
    }
}

struct NaiveVisitor<'a> {
    calls: Vec<Node<'a>>,
}

impl<'a> FileVisitor<'a> for NaiveVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if parsed.language == Language::Python {
            let fn_field = field_ids(Language::Python).function;
            let callee = child_by_field_id(node, fn_field)
                .map(|function| parsed.node_text(function))
                .unwrap_or("");
            if callee.contains("now") || callee.contains("today") || callee.contains("fromtimestamp") {
                self.calls.push(node);
            }
            return;
        }
        self.calls.push(node);
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if self.calls.is_empty() {
            return;
        }
        if parsed.language == Language::Rust {
            out.extend(rust::findings_for_calls(parsed, &self.calls));
        } else {
            out.extend(python::findings_for_calls(parsed, &self.calls));
        }
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let text = parsed.text.as_str();
    let active = match parsed.language {
        Language::Rust => !parsed.is_test && rust::may_have_naive_rust_call(text),
        Language::Python => {
            text.contains("datetime")
                && (text.contains("now") || text.contains("today") || text.contains("fromtimestamp"))
        }
        _ => false,
    };
    active.then(|| Box::new(NaiveVisitor { calls: Vec::new() }) as Box<dyn FileVisitor<'a> + 'a>)
}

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

pub fn run(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
