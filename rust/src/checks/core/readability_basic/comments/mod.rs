use memchr::memchr_iter;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::is_docstring;
use crate::syntax::{COMMENT_KINDS, DOCUMENTATION_PREFIXES, Language, ParsedFile, line_of, named_children};

use self::directives::{
    CHECKED_JAVASCRIPT_SUFFIXES, COMMENT_REMEDIATION, DIRECTIVE_COMMENT_PATTERN, DOC_REMEDIATION, DOC_TEXT_HINT,
    FRAMEWORK_DECORATOR_NAMES, JSDOC_DECORATION, SCRIPT_METADATA, SCRIPT_METADATA_MARKER, TYPE_TAG,
};

pub mod directives;

pub const CHECK_ID: &str = "STR-4";
pub const PYTHON: Language = Language::Python;
pub const PREVIEW_LENGTH: usize = 60;
pub const PREVIEW_WORD_LIMIT: usize = PREVIEW_LENGTH / 2 + 1;

const NON_READING_FIELDS: &[(&str, &str)] = &[
    ("attribute", "attribute"),
    ("keyword_argument", "name"),
    ("assignment", "left"),
];
const STRING_PREFIXES: &[u8] = b"rRuUbBfF";
const QUOTE_CHARS: &[u8] = b"\"'";

fn is_documentation(text: &str) -> bool {
    let first_is_leading = text.chars().next().is_some_and(|first| first <= ' ');
    let candidate = if first_is_leading { text.trim_start() } else { text };
    DOCUMENTATION_PREFIXES
        .iter()
        .any(|prefix| candidate.starts_with(prefix))
}

fn publishes_docstring(parsed: &ParsedFile, decorator: Node<'_>) -> bool {
    let expr = decorator.named_child(0);
    let target = match expr {
        Some(node) if node.kind() == "call" => node.child_by_field_name("function"),
        other => other,
    };
    let name_node = match target {
        Some(node) if node.kind() == "attribute" => node.child_by_field_name("attribute"),
        other => other,
    };
    let Some(name_node) = name_node else {
        return false;
    };
    if !FRAMEWORK_DECORATOR_NAMES.contains(&parsed.node_text(name_node)) {
        return false;
    }
    let Some(expr) = expr else {
        return true;
    };
    let Some(arguments) = expr.child_by_field_name("arguments") else {
        return true;
    };
    !named_children(arguments).iter().any(|child| {
        child.kind() == "keyword_argument"
            && child
                .child_by_field_name("name")
                .is_some_and(|name| parsed.node_text(name) == "description")
    })
}

fn framework_docstring_line(parsed: &ParsedFile, decorated: Node<'_>) -> Option<usize> {
    let definition = decorated.child_by_field_name("definition")?;
    if definition.kind() != "function_definition" {
        return None;
    }
    let body = definition.child_by_field_name("body")?;
    if body.named_child_count() == 0 {
        return None;
    }
    let publishes = named_children(decorated)
        .into_iter()
        .any(|child| child.kind() == "decorator" && publishes_docstring(parsed, child));
    if !publishes {
        return None;
    }
    body.named_child(0).map(line_of)
}

fn is_doc_read(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if parsed.node_text(node) != "__doc__" {
        return false;
    }
    let Some(parent) = node.parent() else {
        return false;
    };
    let field = NON_READING_FIELDS
        .iter()
        .find(|(kind, _)| *kind == parent.kind())
        .map(|(_, field)| *field);
    match field {
        None => true,
        Some(field) => parent.child_by_field_name(field).map(|found| found.id()) != Some(node.id()),
    }
}

fn docstring_of(container: Node<'_>) -> Option<Node<'_>> {
    if container.named_child_count() == 0 {
        return None;
    }
    let first = container.named_child(0)?;
    let candidate = if first.kind() == "expression_statement" {
        if first.named_child_count() != 1 {
            return None;
        }
        first.named_child(0)?
    } else {
        first
    };
    is_docstring(candidate).then_some(candidate)
}

fn machine_read_docstring_lines(parsed: &ParsedFile) -> FxHashSet<usize> {
    let mut lines: FxHashSet<usize> = FxHashSet::default();
    for node in parsed.nodes_of(&["decorated_definition"]) {
        if let Some(line) = framework_docstring_line(parsed, node) {
            lines.insert(line);
        }
    }
    if let Some(first) = docstring_of(parsed.root())
        && parsed.text.contains("__doc__")
        && parsed
            .nodes_of(&["identifier"])
            .iter()
            .any(|node| is_doc_read(parsed, *node))
    {
        lines.insert(line_of(first));
    }
    lines
}

fn script_metadata_lines(parsed: &ParsedFile, comment_lines: &FxHashSet<usize>) -> FxHashSet<usize> {
    let normalized = parsed.text.replace("\r\n", "\n");
    let bytes = normalized.as_bytes();
    let mut exempt: FxHashSet<usize> = FxHashSet::default();
    let mut line = 1usize;
    let mut position = 0usize;
    while position < normalized.len() {
        let Some(captures) = SCRIPT_METADATA.captures_at(&normalized, position) else {
            break;
        };
        let Some(whole) = captures.get(0) else {
            break;
        };
        line += memchr_iter(b'\n', &bytes[position..whole.start()]).count();
        let newlines = memchr_iter(b'\n', &bytes[whole.start()..whole.end()]).count();
        if captures.name("type").map(|found| found.as_str()) == Some("script")
            && (line..=line + newlines).all(|candidate| comment_lines.contains(&candidate))
        {
            exempt.extend(line..=line + newlines);
        }
        line += newlines;
        position = whole.end();
    }
    exempt
}

fn starts_with_string(bytes: &[u8], position: usize, length: usize) -> bool {
    let Some(&first) = bytes.get(position) else {
        return false;
    };
    if QUOTE_CHARS.contains(&first) {
        return true;
    }
    if !STRING_PREFIXES.contains(&first) || position + 1 >= length {
        return false;
    }
    let second = bytes[position + 1];
    QUOTE_CHARS.contains(&second)
        || (STRING_PREFIXES.contains(&second) && position + 2 < length && QUOTE_CHARS.contains(&bytes[position + 2]))
}

fn python_docstrings(parsed: &ParsedFile) -> Vec<Node<'_>> {
    let mut docs = Vec::new();
    if let Some(root_first) = docstring_of(parsed.root()) {
        docs.push(root_first);
    }
    let is_ascii = parsed.is_ascii();
    let bytes = parsed.bytes();
    let length = bytes.len();
    for block in parsed.nodes_of(&["block"]) {
        if !is_ascii && !starts_with_string(bytes, block.start_byte(), length) {
            continue;
        }
        if let Some(docstring) = docstring_of(block) {
            docs.push(docstring);
        }
    }
    docs
}

fn is_jsdoc_type_only(text: &str) -> bool {
    let mut any = false;
    for raw_line in text.lines() {
        let cleaned = JSDOC_DECORATION.replace_all(raw_line, "");
        let tag = cleaned.trim();
        if tag.is_empty() {
            continue;
        }
        any = true;
        if !TYPE_TAG.is_match(tag) {
            return false;
        }
    }
    any
}

fn build_findings(
    parsed: &ParsedFile,
    entries: &[(usize, &str, bool)],
    is_checked_js: bool,
    skip_lines: &FxHashSet<usize>,
    doc_lines: &FxHashSet<usize>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for &(line, text, is_doc) in entries {
        if (line == 1 && text.starts_with("#!")) || DIRECTIVE_COMMENT_PATTERN.is_match(text) {
            continue;
        }
        if skip_lines.contains(&line) || (is_doc && doc_lines.contains(&line)) {
            continue;
        }
        if is_checked_js && text.starts_with("/**") && is_jsdoc_type_only(text) {
            continue;
        }
        let simple = !text.contains('\n') && !text.contains('\t') && !text.contains('\r') && !text.contains("  ");
        let shown = if simple {
            text.trim().to_string()
        } else {
            text.split_whitespace()
                .take(PREVIEW_WORD_LIMIT)
                .collect::<Vec<_>>()
                .join(" ")
        };
        let shown: String = shown.chars().take(PREVIEW_LENGTH).collect();
        let message = if is_doc {
            format!("documentation text '{shown}' is {DOC_TEXT_HINT}; {DOC_REMEDIATION}")
        } else {
            format!("comment '{shown}'; {COMMENT_REMEDIATION}")
        };
        findings.push(Finding::code(&parsed.path, line, CHECK_ID, Severity::Error, message));
    }
    findings
}

fn check_comments(parsed: &ParsedFile) -> Vec<Finding> {
    let is_python = parsed.language == PYTHON;
    let comment_nodes = parsed.nodes_of(COMMENT_KINDS);
    let docstrings = if is_python {
        python_docstrings(parsed)
    } else {
        Vec::new()
    };
    if comment_nodes.is_empty() && docstrings.is_empty() {
        return Vec::new();
    }
    let has_meta = is_python && parsed.text.contains(SCRIPT_METADATA_MARKER);
    let has_docstrings = !docstrings.is_empty();
    let mut entries: Vec<(usize, &str, bool)> = Vec::with_capacity(comment_nodes.len() + docstrings.len());
    let mut non_doc_lines: FxHashSet<usize> = FxHashSet::default();
    for node in comment_nodes {
        let line = line_of(node);
        let text = parsed.node_text(node);
        let is_doc = is_documentation(text);
        if has_meta && !is_doc {
            non_doc_lines.insert(line);
        }
        entries.push((line, text, is_doc));
    }
    for node in docstrings {
        entries.push((line_of(node), parsed.node_text(node), true));
    }
    entries.sort_by_key(|entry| entry.0);
    let skip_lines = if has_meta {
        script_metadata_lines(parsed, &non_doc_lines)
    } else {
        FxHashSet::default()
    };
    let doc_lines = if has_docstrings {
        machine_read_docstring_lines(parsed)
    } else {
        FxHashSet::default()
    };
    let is_checked_js = CHECKED_JAVASCRIPT_SUFFIXES
        .iter()
        .any(|suffix| parsed.path.ends_with(suffix));
    build_findings(parsed, &entries, is_checked_js, &skip_lines, &doc_lines)
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "No Comments Except Machine-Read Text",
    summary: "Every comment, doc comment, and docstring. Shebangs and comments that start with a toolchain \
              directive, such as noqa, type: ignore, or eslint-disable, are allowed, and so are Python docstrings \
              of functions under a framework decorator that publishes them, such as an MCP tool or a FastAPI route, \
              module docstrings the module reads through __doc__, PEP 723 script metadata blocks, and JSDoc blocks \
              of only type tags in JavaScript.",
    languages: CheckLanguages::All,
    run: check_comments,
};
