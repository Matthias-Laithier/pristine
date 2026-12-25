use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use super::contract::{CHECK_ID, SUPPRESSION_FIX};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

static SCRIPT_SUPPRESSION: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?:^|//|/\*)\s*(?P<directive>@ts-(?:ignore|nocheck))\b").ok());
static PYTHON_SUPPRESSION: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?:^|#)\s*(?P<directive>(?:type|pyright):\s*ignore)\b").ok());

fn directive<'a>(regex: &LazyLock<Option<Regex>>, comment: &'a str, skip_coded: bool) -> Option<&'a str> {
    regex.as_ref()?.captures_iter(comment).find_map(|captures| {
        let whole = captures.get(0)?;
        if skip_coded && comment[whole.end()..].starts_with('[') {
            return None;
        }
        captures.name("directive").map(|directive| directive.as_str())
    })
}

pub(super) fn comment_suppression_finding(parsed: &ParsedFile, node: Node<'_>, python: bool) -> Option<Finding> {
    let comment = parsed.comment_text(node);
    let regex = if python {
        &PYTHON_SUPPRESSION
    } else {
        &SCRIPT_SUPPRESSION
    };
    let directive = directive(regex, &comment.text, python)?;
    Some(Finding::code(
        parsed.path.clone(),
        comment.line,
        CHECK_ID,
        Severity::Error,
        format!("'{directive}' without an error code; {SUPPRESSION_FIX}"),
    ))
}

pub(super) fn suppression_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let python = parsed.language == Language::Python;
    let may_suppress = if python {
        parsed.text.contains("ignore")
    } else {
        parsed.text.contains("@ts-ignore") || parsed.text.contains("@ts-nocheck")
    };
    if !may_suppress {
        return Vec::new();
    }
    parsed
        .comments()
        .into_iter()
        .filter_map(|comment| {
            let regex = if python {
                &PYTHON_SUPPRESSION
            } else {
                &SCRIPT_SUPPRESSION
            };
            let directive = directive(regex, &comment.text, python)?;
            Some(Finding::code(
                parsed.path.clone(),
                comment.line,
                CHECK_ID,
                Severity::Error,
                format!("'{directive}' without an error code; {SUPPRESSION_FIX}"),
            ))
        })
        .collect()
}
