use std::sync::LazyLock;

use regex::Regex;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::compact_str;
use crate::syntax::{Language, ParsedFile};

use super::contract::finding;

const RUSTFMT_BYPASS_MSG: &str = "remove the rustfmt bypass and format the code";
const BLANKET_ALLOW_MSG: &str = "replace the blanket lint allowance with a targeted lint scope or fix the violation";
const BLANKET_NOQA_MSG: &str = "replace blanket noqa with a targeted rule code or fix the violation";
const FORMATTER_BYPASS_MSG: &str = "remove the formatter bypass and format the code";

pub(crate) const BYPASSES: FileCheck = FileCheck {
    check_id: "STR-30",
    title: "Python Formatter and Linter Bypasses",
    summary: "Python fmt: off, fmt: skip, yapf: disable, blanket noqa and E501 suppressions, including Ruff and Flake8 directives.",
    languages: CheckLanguages::All,
    run: check_bypasses,
};

static FORMAT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(?:#|;)\s*(?:fmt\s*:\s*(?:off|skip)|yapf\s*:\s*disable)\b").ok());
static NOQA: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)#\s*(?:(?:ruff|flake8)\s*:\s*)?noqa\b([^#;]*)").ok());
static CODE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?i)[A-Z]+\d+\b").ok());

fn noqa_message(suffix: &str) -> Option<&'static str> {
    let Some(after_colon) = suffix.strip_prefix(':') else {
        return Some(BLANKET_NOQA_MSG);
    };
    let starts_with_code = CODE
        .as_ref()
        .and_then(|regex| regex.find(after_colon.trim()))
        .is_some_and(|found| found.start() == 0);
    if !starts_with_code {
        return Some(BLANKET_NOQA_MSG);
    }
    CODE.as_ref()
        .is_some_and(|regex| {
            regex
                .find_iter(suffix)
                .any(|found| found.as_str().eq_ignore_ascii_case("E501"))
        })
        .then_some("split the line instead of suppressing E501")
}
fn bypass(comment: &str) -> Option<&'static str> {
    if FORMAT.as_ref().is_some_and(|regex| regex.is_match(comment)) {
        return Some(FORMATTER_BYPASS_MSG);
    }
    NOQA.as_ref()?.captures_iter(comment).find_map(|captures| {
        let suffix = captures.get(1).map_or("", |found| found.as_str()).trim();
        noqa_message(suffix)
    })
}
fn rust_attribute_bypass(raw: &str) -> Option<&'static str> {
    let compact = compact_str(raw);
    let inner = compact
        .strip_prefix("#![")
        .or_else(|| compact.strip_prefix("#["))?
        .strip_suffix(']')?;
    if inner == "rustfmt::skip" {
        return Some(RUSTFMT_BYPASS_MSG);
    }
    inner
        .strip_prefix("allow(")?
        .strip_suffix(')')?
        .split(',')
        .any(|argument| matches!(argument, "warnings" | "clippy::all" | "clippy::pedantic"))
        .then_some(BLANKET_ALLOW_MSG)
}
fn rust_bypasses(parsed: &ParsedFile) -> Vec<Finding> {
    parsed
        .nodes_of(&["attribute_item", "inner_attribute_item"])
        .into_iter()
        .filter_map(|node| {
            rust_attribute_bypass(parsed.node_text(node))
                .map(|message| finding(parsed, node, "STR-30", Severity::Error, message))
        })
        .collect()
}
fn check_bypasses(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language.is_rust() {
        return rust_bypasses(parsed);
    }
    if parsed.language != Language::Python {
        return Vec::new();
    }
    parsed
        .nodes_of(&["comment"])
        .into_iter()
        .filter_map(|node| {
            bypass(parsed.node_text(node)).map(|message| finding(parsed, node, "STR-30", Severity::Error, message))
        })
        .collect()
}
