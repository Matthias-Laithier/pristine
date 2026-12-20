use rustc_hash::FxHashSet;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

use super::rules::{
    CHECK_ID, CHECKED_JAVASCRIPT_SUFFIXES, DIRECTIVE_COMMENT_PATTERN, JSDOC_DECORATION, PREVIEW_LENGTH,
    PREVIEW_WORD_LIMIT, TYPE_TAG,
};

const DOC_TEXT_HINT: &str =
    "allowed only on units a framework or published reference generator reads (STR-4 exceptions)";
const COMMENT_REMEDIATION: &str = concat!(
    "do NOT just delete it — first make the code itself carry every piece of intent, ",
    "invariant, or edge-case detail (rename identifiers/types, extract named helpers or constants, tighten types, or ",
    "simplify control flow so the code is fully self-explanatory), then remove the comment"
);
const DOC_REMEDIATION: &str = concat!(
    "do NOT just delete it — preserve all intent, contracts, and edge-case details in ",
    "clear names, types, and structure so the code is self-explanatory on its own, then remove the documentation text"
);

pub(super) type Entry<'a> = (usize, &'a str, bool);

struct EntryContext<'a> {
    parsed: &'a ParsedFile,
    is_checked_js: bool,
    skip_lines: &'a FxHashSet<usize>,
    doc_lines: &'a FxHashSet<usize>,
}

fn is_safety_directive(text: &str) -> bool {
    text.trim_start().strip_prefix("//").is_some_and(|rest| {
        !rest.starts_with('/') && !rest.starts_with('!') && rest.trim_start().starts_with("SAFETY:")
    })
}

fn is_jsdoc_type_only(text: &str) -> bool {
    let Some(decoration) = JSDOC_DECORATION.as_ref() else {
        return false;
    };
    let mut tags = text
        .lines()
        .map(|line| decoration.replace_all(line, ""))
        .filter(|line| !line.trim().is_empty())
        .peekable();
    tags.peek().is_some() && tags.all(|tag| TYPE_TAG.as_ref().is_some_and(|regex| regex.is_match(tag.trim())))
}

fn preview(text: &str) -> String {
    if !text.contains(['\n', '\t', '\r']) && !text.contains("  ") {
        return text.trim().chars().take(PREVIEW_LENGTH).collect();
    }
    text.split_whitespace()
        .take(PREVIEW_WORD_LIMIT)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(PREVIEW_LENGTH)
        .collect()
}

impl EntryContext<'_> {
    fn exempt(&self, (line, text, is_doc): Entry<'_>) -> bool {
        let is_rust = self.parsed.language == Language::Rust;
        let directive = DIRECTIVE_COMMENT_PATTERN
            .as_ref()
            .is_some_and(|regex| regex.is_match(text));
        if (line == 1 && text.starts_with("#!")) || directive || (is_rust && is_safety_directive(text)) {
            return true;
        }
        if self.skip_lines.contains(&line) || (is_doc && self.doc_lines.contains(&line)) {
            return true;
        }
        self.is_checked_js && text.starts_with("/**") && is_jsdoc_type_only(text)
    }

    fn finding(&self, (line, text, is_doc): Entry<'_>) -> Finding {
        let shown = preview(text);
        let message = if is_doc {
            format!("documentation text '{shown}' is {DOC_TEXT_HINT}; {DOC_REMEDIATION}")
        } else {
            format!("comment '{shown}'; {COMMENT_REMEDIATION}")
        };
        Finding::code(&self.parsed.path, line, CHECK_ID, Severity::Error, message)
    }
}

pub(super) fn build_findings(
    parsed: &ParsedFile,
    entries: &[Entry<'_>],
    skip_lines: &FxHashSet<usize>,
    doc_lines: &FxHashSet<usize>,
) -> Vec<Finding> {
    let context = EntryContext {
        parsed,
        is_checked_js: CHECKED_JAVASCRIPT_SUFFIXES
            .iter()
            .any(|suffix| parsed.path.ends_with(suffix)),
        skip_lines,
        doc_lines,
    };
    entries
        .iter()
        .filter(|entry| !context.exempt(**entry))
        .map(|entry| context.finding(*entry))
        .collect()
}
