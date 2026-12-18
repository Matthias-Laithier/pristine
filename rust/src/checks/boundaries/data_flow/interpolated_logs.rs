use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::common::py_non_comment_children;
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of, named_children};

pub const CHECK_ID: &str = "SAFE-9";
const LOG_METHOD_NAMES: &str = "debug info warning warn error exception critical log";
const NON_MESSAGE_KINDS: &[&str] = &["comment", "keyword_argument"];

type MessageBuilder = for<'tree> fn(&ParsedFile, Node<'tree>) -> Option<&'static str>;
type LogScan = (&'static str, MessageBuilder);

static LOG_METHODS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| LOG_METHOD_NAMES.split(' ').collect());
static PYTHON_LOGGER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:(?:.+\.)?_?(?:logger|log|LOGGER|LOG)|logging)$").ok());
static SCRIPT_LOGGER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:console|(?:.+\.)?_?(?:logger|log|LOGGER|LOG))$").ok());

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

fn may_interpolate_log(parsed: &ParsedFile) -> bool {
    let text = &parsed.text;
    let bytes = text.as_bytes();
    if parsed.language == Language::Python {
        return (text.contains("log") || text.contains("LOG"))
            && (bytes.contains(&b'{') || bytes.contains(&b'%') || text.contains("format") || bytes.contains(&b'+'));
    }
    parsed.language.is_script()
        && (text.contains("log") || text.contains("LOG") || text.contains("console"))
        && (text.contains("${") || bytes.contains(&b'+'))
}

fn logger_call(parsed: &ParsedFile, function: Node<'_>, field: &str, logger: &Option<Regex>) -> bool {
    let Some(method) = parsed.text_of(function.child_by_field_name(field)) else {
        return false;
    };
    let receiver = parsed.text_of(function.child_by_field_name("object")).unwrap_or("");
    LOG_METHODS.contains(method) && logger.as_ref().is_some_and(|pattern| pattern.is_match(receiver))
}

fn python_message_builder(parsed: &ParsedFile, call: Node<'_>) -> Option<&'static str> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "attribute" || !logger_call(parsed, function, "attribute", &PYTHON_LOGGER) {
        return None;
    }
    let method = parsed.text_of(function.child_by_field_name("attribute"))?;
    let arguments = call.child_by_field_name("arguments")?;
    let position = usize::from(method == "log");
    let message = py_non_comment_children(arguments)
        .into_iter()
        .filter(|argument| !NON_MESSAGE_KINDS.contains(&argument.kind()))
        .nth(position)?;
    parsed.built_string(message).map(|built| built.method)
}

fn script_interpolation(parsed: &ParsedFile, message: Node<'_>) -> Option<&'static str> {
    if message.kind() == "template_string" {
        let substituted = named_children(message)
            .iter()
            .any(|child| child.kind() == "template_substitution");
        return substituted.then_some("template interpolation");
    }
    if message.kind() != "binary_expression" || parsed.text_of(message.child_by_field_name("operator")) != Some("+") {
        return None;
    }
    let operands = [
        message.child_by_field_name("left"),
        message.child_by_field_name("right"),
    ];
    let has_string = operands
        .into_iter()
        .flatten()
        .any(|operand| matches!(operand.kind(), "string" | "template_string"));
    has_string.then_some("string concatenation")
}

fn script_message_builder(parsed: &ParsedFile, call: Node<'_>) -> Option<&'static str> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "member_expression" || !logger_call(parsed, function, "property", &SCRIPT_LOGGER) {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    let message = named_children(arguments)
        .into_iter()
        .find(|argument| argument.kind() != "comment")?;
    script_interpolation(parsed, message)
}

fn check_interpolated_logs(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_interpolate_log(parsed) {
        return Vec::new();
    }
    let (call_kind, builder): LogScan = match parsed.language {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::boundaries::data_flow::common::test_support::{finding_lines, parse_language as parse};

    fn lines(parsed: &ParsedFile) -> Vec<usize> {
        finding_lines(parsed, check_interpolated_logs)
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
        let parsed = parse("orders.py", source, Language::Python);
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
        let parsed = parse("application.ts", source, Language::TypeScript);
        assert_eq!(lines(&parsed), vec![2, 3, 4]);
    }

    #[test]
    fn ignores_constant_messages() {
        let parsed = parse(
            "orders.py",
            "logger.info('order shipped')\nlogger.info('order %s', order)\n",
            Language::Python,
        );
        assert!(lines(&parsed).is_empty());
    }
}
