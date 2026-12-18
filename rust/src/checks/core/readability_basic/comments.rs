use memchr::memchr;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{COMMENT_KINDS, Language, ParsedFile, line_of};

mod rules;

use rules::{
    CHECK_ID, CHECKED_JAVASCRIPT_SUFFIXES, DIRECTIVE_COMMENT_PATTERN, JSDOC_DECORATION, PREVIEW_LENGTH,
    PREVIEW_WORD_LIMIT, SCRIPT_METADATA_MARKER, TYPE_TAG, is_documentation, machine_read_docstring_lines,
    python_docstrings, script_metadata_lines,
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

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "No Comments Except Machine-Read Text",
    summary: concat!(
        "Every comment, doc comment, and docstring. Shebangs and comments that start with a toolchain ",
        "directive, such as noqa, type: ignore, or eslint-disable, are allowed, and so are Python docstrings ",
        "of functions under a framework decorator that publishes them, such as an MCP tool or a FastAPI route, ",
        "module docstrings the module reads through __doc__, PEP 723 script metadata blocks, and JSDoc blocks ",
        "of only type tags in JavaScript."
    ),
    languages: CheckLanguages::All,
    run: check_comments,
};

type Entry<'a> = (usize, &'a str, bool);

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

fn collect_entries<'a>(
    parsed: &'a ParsedFile,
    comments: Vec<Node<'a>>,
    docstrings: &[Node<'a>],
    has_meta: bool,
) -> (Vec<Entry<'a>>, FxHashSet<usize>) {
    let mut non_doc_lines = FxHashSet::default();
    let mut entries: Vec<Entry<'a>> = comments
        .into_iter()
        .map(|node| {
            let (line, text) = (line_of(node), parsed.node_text(node));
            let is_doc = is_documentation(text);
            if has_meta && !is_doc {
                non_doc_lines.insert(line);
            }
            (line, text, is_doc)
        })
        .collect();
    entries.extend(
        docstrings
            .iter()
            .map(|node| (line_of(*node), parsed.node_text(*node), true)),
    );
    entries.sort_by_key(|entry| entry.0);
    (entries, non_doc_lines)
}

fn build_findings(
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

fn check_comments(parsed: &ParsedFile) -> Vec<Finding> {
    let is_python = parsed.language == Language::Python;
    if !is_python && memchr(b'#', parsed.bytes()).is_none() && memchr(b'/', parsed.bytes()).is_none() {
        return Vec::new();
    }
    let docstrings = if is_python {
        python_docstrings(parsed)
    } else {
        Vec::new()
    };
    let has_meta = is_python && parsed.text.contains(SCRIPT_METADATA_MARKER);
    let (entries, non_doc_lines) = collect_entries(parsed, parsed.nodes_of(COMMENT_KINDS), &docstrings, has_meta);
    let skip_lines = if has_meta {
        script_metadata_lines(parsed, &non_doc_lines)
    } else {
        FxHashSet::default()
    };
    let doc_lines = if docstrings.is_empty() {
        FxHashSet::default()
    } else {
        machine_read_docstring_lines(parsed)
    };
    build_findings(parsed, &entries, &skip_lines, &doc_lines)
}
