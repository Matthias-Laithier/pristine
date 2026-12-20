#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::checks::core::readability_python::contract::finding;
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::compact_str;
use crate::syntax::{Language, ParsedFile};

const RUSTFMT_BYPASS_MSG: &str = "remove the rustfmt bypass and format the code";
const BLANKET_ALLOW_MSG: &str = "replace the blanket lint allowance with a targeted lint scope or fix the violation";
const BLANKET_NOQA_MSG: &str = "replace blanket noqa with a targeted rule code or fix the violation";
const FORMATTER_BYPASS_MSG: &str = "remove the formatter bypass and format the code";
const MAX_CFG_ATTR_DEPTH: usize = 8;
const BROAD_RUST_LINTS: &[&str] = &[
    "warnings",
    "clippy::all",
    "clippy::pedantic",
    "clippy::nursery",
    "clippy::restriction",
    "clippy::cargo",
    "clippy::complexity",
    "clippy::correctness",
    "clippy::perf",
    "clippy::style",
    "clippy::suspicious",
];

const PYTHON_BYPASS_KINDS: &[&str] = &["comment"];
const RUST_BYPASS_KINDS: &[&str] = &["attribute_item", "inner_attribute_item"];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: "STR-30",
        anchor: FindingScope::Line,
        title: "Formatter and Linter Bypasses",
        summary: concat!(
            "Python fmt: off, fmt: skip, yapf: disable, blanket noqa and E501 suppressions (Ruff/Flake8), and Rust ",
            "#[rustfmt::skip], blanket #[allow(...)]/#![allow(...)] on broad lint groups (warnings, clippy::all, ",
            "clippy::pedantic, etc.), and broad conditional #[cfg_attr(..., allow(...))]/#[cfg_attr(..., rustfmt::skip)]."
        ),
        languages: CheckLanguages::PythonAndRust,
        run: check_bypasses,
    },
    visitor: NodeVisitor::Stateless {
        kinds: visitor_kinds,
        prefilter: visitor_prefilter,
        visit: visit_node,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/bypass.rs",
    "#[allow(warnings)]\nfn run() -> u8 { 1 }\n",
));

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
fn advance_string_state(ch: char, in_string: &mut bool, escaped: &mut bool) {
    if *escaped {
        *escaped = false;
    } else if ch == '\\' {
        *escaped = true;
    } else if ch == '"' {
        *in_string = false;
    }
}

fn split_top_level_args(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (index, ch) in text.char_indices() {
        if in_string {
            advance_string_state(ch, &mut in_string, &mut escaped);
            continue;
        }
        match ch {
            '"' => in_string = true,
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    if start <= text.len() {
        parts.push(&text[start..]);
    }
    parts
}

fn rust_inner_bypass(inner: &str, depth: usize) -> Option<&'static str> {
    if depth >= MAX_CFG_ATTR_DEPTH {
        return None;
    }
    if inner == "rustfmt::skip" {
        return Some(RUSTFMT_BYPASS_MSG);
    }
    if let Some(args) = inner
        .strip_prefix("allow(")
        .or_else(|| inner.strip_prefix("expect("))
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return split_top_level_args(args)
            .into_iter()
            .any(|argument| BROAD_RUST_LINTS.contains(&argument))
            .then_some(BLANKET_ALLOW_MSG);
    }
    let cfg_args = inner.strip_prefix("cfg_attr(")?.strip_suffix(')')?;
    split_top_level_args(cfg_args)
        .into_iter()
        .skip(1)
        .find_map(|attribute| rust_inner_bypass(attribute, depth + 1))
}

fn rust_attribute_bypass(raw: &str) -> Option<&'static str> {
    let compact = compact_str(raw);
    let inner = compact
        .strip_prefix("#![")
        .or_else(|| compact.strip_prefix("#["))?
        .strip_suffix(']')?;
    rust_inner_bypass(inner, 0)
}
fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Python => PYTHON_BYPASS_KINDS,
        Language::Rust => RUST_BYPASS_KINDS,
        _ => &[],
    }
}

fn visitor_prefilter(parsed: &ParsedFile) -> bool {
    matches!(parsed.language, Language::Python | Language::Rust)
}

fn visit_node(parsed: &ParsedFile, node: Node<'_>, out: &mut Vec<Finding>) {
    let text = parsed.node_text(node);
    let message = if parsed.language.is_rust() {
        rust_attribute_bypass(text)
    } else {
        bypass(text)
    };
    if let Some(message) = message {
        out.push(finding(parsed, node, "STR-30", Severity::Error, message));
    }
}

fn check_bypasses(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
