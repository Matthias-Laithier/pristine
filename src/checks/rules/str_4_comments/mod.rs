use memchr::memchr;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::Finding;
use crate::syntax::{COMMENT_KINDS, Language, ParsedFile, line_of};

mod entries;
mod rules;
#[cfg(test)]
mod tests;

use entries::{Entry, build_findings};
use rules::{
    CHECK_ID, SCRIPT_METADATA_MARKER, is_documentation, machine_read_docstring_lines, python_docstrings,
    script_metadata_lines,
};

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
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
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/commented.rs",
    "// explains the obvious\nfn run() -> u8 { 1 }\n",
));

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

fn visitor_kinds(_language: Language) -> &'static [&'static str] {
    COMMENT_KINDS
}

struct CommentsVisitor<'a> {
    comments: Vec<Node<'a>>,
}

impl<'a> FileVisitor<'a> for CommentsVisitor<'a> {
    fn visit(&mut self, _parsed: &'a ParsedFile, node: Node<'a>) {
        self.comments.push(node);
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        let is_python = parsed.language == Language::Python;
        let docstrings = if is_python {
            python_docstrings(parsed)
        } else {
            Vec::new()
        };
        if self.comments.is_empty() && docstrings.is_empty() {
            return;
        }
        let has_meta = is_python && parsed.text.contains(SCRIPT_METADATA_MARKER);
        let (entries, non_doc_lines) = collect_entries(parsed, self.comments, &docstrings, has_meta);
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
        out.extend(build_findings(parsed, &entries, &skip_lines, &doc_lines));
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let is_python = parsed.language == Language::Python;
    if !is_python && memchr(b'#', parsed.bytes()).is_none() && memchr(b'/', parsed.bytes()).is_none() {
        return None;
    }
    Some(Box::new(CommentsVisitor { comments: Vec::new() }))
}

fn check_comments(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
