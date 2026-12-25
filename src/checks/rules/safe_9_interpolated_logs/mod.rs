mod rust;

#[cfg(test)]
mod rust_tests;
#[cfg(test)]
mod tests;

use std::num::NonZeroU16;
use std::sync::LazyLock;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::boundaries::data_flow::common::py_non_comment_children;
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{Language, ParsedFile, line_of, named_children};

pub const CHECK_ID: &str = "SAFE-9";
const LOG_METHOD_NAMES: &str = "debug info warning warn error exception critical log";
const NON_MESSAGE_KINDS: &[&str] = &["comment", "keyword_argument"];

static LOG_METHODS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| LOG_METHOD_NAMES.split(' ').collect());

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Constant Log Messages",
        summary: "Python logging calls whose message is built by an f-string, %-formatting, str.format, or string \
                  concatenation, on logger, log, and logging. JS/TS console, logger and log messages built with template \
                  interpolation or literal-string concatenation; Rust log/tracing messages built with format! or dynamic \
                  string concatenation. Constant messages, format placeholders and structured fields are exempt.",
        languages: CheckLanguages::All,
        run: check_interpolated_logs,
    },
    visitor: NodeVisitor::Stateless {
        kinds: visitor_kinds,
        prefilter: may_interpolate_log,
        visit: visit_interpolated_log,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/logging.rs",
    "fn emit(id: u64) {\n    tracing::info!(\"{}\", format!(\"order {id}\"));\n}\n",
));

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Python => &["call"],
        Language::Rust => &["macro_invocation"],
        lang if lang.is_script() => &["call_expression"],
        _ => &[],
    }
}

fn may_interpolate_log(parsed: &ParsedFile) -> bool {
    let text = &parsed.text;
    let bytes = text.as_bytes();
    match parsed.language {
        Language::Python => {
            (text.contains("log") || text.contains("LOG"))
                && (bytes.contains(&b'{') || bytes.contains(&b'%') || text.contains("format") || bytes.contains(&b'+'))
        }
        Language::Rust => rust::may_interpolate(parsed),
        language if language.is_script() => {
            (text.contains("log") || text.contains("LOG") || text.contains("console"))
                && (text.contains("${") || bytes.contains(&b'+'))
        }
        _ => false,
    }
}

fn is_logger_receiver(receiver: &str, script: bool) -> bool {
    if script && receiver == "console" {
        return true;
    }
    if !script && receiver == "logging" {
        return true;
    }
    let tail = match receiver.rsplit_once('.') {
        Some(("", _)) => return false,
        Some((_, tail)) => tail,
        None => receiver,
    };
    let tail = tail.strip_prefix('_').unwrap_or(tail);
    matches!(tail, "logger" | "log" | "LOGGER" | "LOG")
}

fn script_property_field_id(language: Language) -> Option<NonZeroU16> {
    static IDS: LazyLock<[Option<NonZeroU16>; 3]> = LazyLock::new(|| {
        [
            Language::TypeScript.ts_language().field_id_for_name("property"),
            Language::Tsx.ts_language().field_id_for_name("property"),
            Language::JavaScript.ts_language().field_id_for_name("property"),
        ]
    });
    match language {
        Language::TypeScript => IDS[0],
        Language::Tsx => IDS[1],
        Language::JavaScript => IDS[2],
        _ => None,
    }
}

fn logger_call(parsed: &ParsedFile, function: Node<'_>, field: Option<NonZeroU16>, script: bool) -> bool {
    let Some(method) = parsed.text_of(child_by_field_id(function, field)) else {
        return false;
    };
    let receiver = parsed
        .text_of(child_by_field_id(function, field_ids(parsed.language).object))
        .unwrap_or("");
    LOG_METHODS.contains(method) && is_logger_receiver(receiver, script)
}

fn python_message_builder(parsed: &ParsedFile, call: Node<'_>) -> Option<&'static str> {
    let fields = field_ids(Language::Python);
    let function = child_by_field_id(call, fields.function)?;
    if parsed.kind_of(function) != "attribute" || !logger_call(parsed, function, fields.attribute, false) {
        return None;
    }
    let method = parsed.text_of(child_by_field_id(function, fields.attribute))?;
    let arguments = child_by_field_id(call, fields.arguments)?;
    let position = usize::from(method == "log");
    let message = py_non_comment_children(arguments)
        .into_iter()
        .filter(|argument| !NON_MESSAGE_KINDS.contains(&parsed.kind_of(*argument)))
        .nth(position)?;
    parsed.built_string(message).map(|built| built.method)
}

fn script_interpolation(parsed: &ParsedFile, message: Node<'_>) -> Option<&'static str> {
    if parsed.kind_of(message) == "template_string" {
        let substituted = named_children(message)
            .iter()
            .any(|child| parsed.kind_of(*child) == "template_substitution");
        return substituted.then_some("template interpolation");
    }
    let fields = field_ids(parsed.language);
    if parsed.kind_of(message) != "binary_expression"
        || parsed.text_of(child_by_field_id(message, fields.operator)) != Some("+")
    {
        return None;
    }
    let operands = [
        child_by_field_id(message, fields.left),
        child_by_field_id(message, fields.right),
    ];
    let has_string = operands
        .into_iter()
        .flatten()
        .any(|operand| matches!(parsed.kind_of(operand), "string" | "template_string"));
    has_string.then_some("string concatenation")
}

fn script_message_builder(parsed: &ParsedFile, call: Node<'_>) -> Option<&'static str> {
    let fields = field_ids(parsed.language);
    let function = child_by_field_id(call, fields.function)?;
    if parsed.kind_of(function) != "member_expression"
        || !logger_call(parsed, function, script_property_field_id(parsed.language), true)
    {
        return None;
    }
    let arguments = child_by_field_id(call, fields.arguments)?;
    let message = named_children(arguments)
        .into_iter()
        .find(|argument| parsed.kind_of(*argument) != "comment")?;
    script_interpolation(parsed, message)
}

fn visit_interpolated_log(parsed: &ParsedFile, node: Node<'_>, findings: &mut Vec<Finding>) {
    let builder = match parsed.language {
        Language::Python => python_message_builder(parsed, node),
        Language::Rust => rust::message_builder(parsed, node),
        language if language.is_script() => script_message_builder(parsed, node),
        _ => None,
    };
    let Some(builder) = builder else {
        return;
    };
    findings.push(Finding::code(
        parsed.path.clone(),
        line_of(node),
        CHECK_ID,
        Severity::Warning,
        format!(
            "log message is built with {builder}; log a constant message and pass the values as arguments \
             or structured fields, keeping personal data out"
        ),
    ));
}

fn check_interpolated_logs(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
