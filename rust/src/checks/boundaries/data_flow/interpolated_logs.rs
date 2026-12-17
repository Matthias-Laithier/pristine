//! SAFE-9: log messages built by interpolation instead of constant messages.

use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use super::common::py_non_comment_children;
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of, named_children};

pub const CHECK_ID: &str = "SAFE-9";

const LOG_METHODS: &[&str] = &[
    "debug",
    "info",
    "warning",
    "warn",
    "error",
    "exception",
    "critical",
    "log",
];
const NON_MESSAGE_KINDS: &[&str] = &["comment", "keyword_argument"];

static PYTHON_LOGGER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(?:.+\.)?_?(?:logger|log|LOGGER|LOG)|logging)$").expect("valid python logger regex")
});
static SCRIPT_LOGGER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:console|(?:.+\.)?_?(?:logger|log|LOGGER|LOG))$").expect("valid script logger regex")
});

fn may_interpolate_log(parsed: &ParsedFile) -> bool {
    let text = &parsed.text;
    if parsed.language == Language::Python {
        return (text.contains("log") || text.contains("LOG"))
            && ["{", "%", "format", "+"].iter().any(|op| text.contains(op));
    }
    parsed.language.is_script()
        && (text.contains("log") || text.contains("LOG") || text.contains("console"))
        && (text.contains("${") || text.contains("+"))
}

fn python_message_builder(parsed: &ParsedFile, call: Node<'_>) -> Option<&'static str> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "attribute" {
        return None;
    }
    let method = parsed.text_of(function.child_by_field_name("attribute"))?;
    if !LOG_METHODS.contains(&method) {
        return None;
    }
    let object = parsed.text_of(function.child_by_field_name("object")).unwrap_or("");
    if !PYTHON_LOGGER.is_match(object) {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    let positional: Vec<Node<'_>> = py_non_comment_children(arguments)
        .into_iter()
        .filter(|argument| !NON_MESSAGE_KINDS.contains(&argument.kind()))
        .collect();
    let position = usize::from(method == "log");
    let message = *positional.get(position)?;
    parsed.built_string(message).map(|built| built.method)
}

fn script_message_builder(parsed: &ParsedFile, call: Node<'_>) -> Option<&'static str> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "member_expression" {
        return None;
    }
    let method = parsed.text_of(function.child_by_field_name("property"))?;
    if !LOG_METHODS.contains(&method) {
        return None;
    }
    let object = parsed.text_of(function.child_by_field_name("object")).unwrap_or("");
    if !SCRIPT_LOGGER.is_match(object) {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    let message = named_children(arguments)
        .into_iter()
        .find(|argument| argument.kind() != "comment")?;
    if message.kind() == "template_string"
        && named_children(message)
            .iter()
            .any(|child| child.kind() == "template_substitution")
    {
        return Some("template interpolation");
    }
    if message.kind() == "binary_expression" && parsed.text_of(message.child_by_field_name("operator")) == Some("+") {
        let left = message.child_by_field_name("left");
        let right = message.child_by_field_name("right");
        let has_string = [left, right]
            .into_iter()
            .flatten()
            .any(|operand| operand.kind() == "string" || operand.kind() == "template_string");
        return has_string.then_some("string concatenation");
    }
    None
}

fn check_interpolated_logs(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_interpolate_log(parsed) {
        return Vec::new();
    }
    let (call_kind, builder): (&str, fn(&ParsedFile, Node<'_>) -> Option<&'static str>) = match parsed.language {
        Language::Python => ("call", python_message_builder),
        language if language.is_script() => ("call_expression", script_message_builder),
        _ => return Vec::new(),
    };
    let mut findings = Vec::new();
    for node in parsed.nodes_of(&[call_kind]) {
        let Some(builder) = builder(parsed, node) else {
            continue;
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
    findings
}

pub const INTERPOLATED_LOGS: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Constant Log Messages",
    summary: "Python logging calls whose message is built by an f-string, %-formatting, str.format, or string \
              concatenation, on logger, log, and logging. JS/TS console, logger and log messages built with template \
              interpolation or literal-string concatenation; constant messages, format placeholders and structured \
              fields are exempt.",
    languages: CheckLanguages::All,
    run: check_interpolated_logs,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(name: &str, text: &str) -> ParsedFile {
        ParsedFile::parse(name.to_string(), Language::Python, text.to_string(), false).expect("parse")
    }

    fn parse_script(name: &str, text: &str) -> ParsedFile {
        ParsedFile::parse(name.to_string(), Language::TypeScript, text.to_string(), false).expect("parse")
    }

    fn lines(parsed: &ParsedFile) -> Vec<usize> {
        check_interpolated_logs(parsed)
            .into_iter()
            .map(|finding| finding.line)
            .collect()
    }

    #[test]
    fn flags_python_interpolated_messages() {
        let source = "import logging\n\n\
                      logger.info(f\"order {order_id} shipped\")\n\
                      log.warning(\"order %s shipped\" % order_id)\n\
                      logging.error(\"order {} shipped\".format(order_id))\n\
                      self.logger.debug(\"order \" + order_id)\n\
                      logger.log(logging.INFO, f\"order {order_id} shipped\")\n\
                      logger.info(\"order \" f\"{order_id}\")\n\
                      logger.info(\"order \" + order_id + suffix)\n\
                      logger.info(\"order %s shipped\", order_id)\n\
                      logger.info(\"order shipped\", extra={\"order_id\": order_id})\n\
                      logger.info(\"order \" + \"shipped\" + \"!\")\n\
                      print(f\"order {order_id} shipped\")\n\
                      metrics.info(f\"order {order_id} shipped\")\n";
        let parsed = parse("orders.py", source);
        assert_eq!(lines(&parsed), vec![3, 4, 5, 6, 7, 8, 9]);
    }

    #[test]
    fn flags_script_template_and_concatenation_messages() {
        let source = "function report(value) {\n\
                      \x20 console.log(`loaded ${value}`);\n\
                      \x20 logger.info('loaded ' + value);\n\
                      \x20 log.error(`failed ${value}`);\n\
                      \x20 console.log('loaded %s', value);\n\
                      \x20 logger.info({ value }, 'loaded');\n\
                      \x20 logger.info('loaded', { value });\n\
                      \x20 console.info(`constant`);\n\
                      \x20 metrics.log(`metric ${value}`);\n\
                      \x20 console.log(value + count);\n\
                      }\n";
        let parsed = parse_script("application.ts", source);
        assert_eq!(lines(&parsed), vec![2, 3, 4]);
    }

    #[test]
    fn ignores_constant_messages() {
        let parsed = parse(
            "orders.py",
            "logger.info('order shipped')\nlogger.info('order %s', order)\n",
        );
        assert!(lines(&parsed).is_empty());
    }
}
