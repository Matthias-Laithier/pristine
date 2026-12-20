use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use super::excluded_scope;
use super::patterns::{NETWORK, PROCESS, WorkSpec};
use super::scan::Hit;
use crate::syntax::parsing::typed_subtree_nodes;
use crate::syntax::{ParsedFile, named_children};

const NETWORK_SOURCE: &str = concat!(
    r"\breqwest::blocking::[A-Za-z_][A-Za-z0-9_:]*\s*\(",
    r"|(?:[A-Za-z_][A-Za-z0-9_]*::)*(?:TcpStream::connect|UdpSocket::bind|PgPool::connect|",
    r"SqlitePool::connect|Connection::open|Client::connect)\s*\(",
    r"|(?:[A-Za-z_][A-Za-z0-9_]*::)*redis::Client::open\s*\(",
    r"|(?:[A-Za-z_][A-Za-z0-9_]*::)*Client::new\s*\([^;]*?\)\s*\.\s*(?:get|post|send)\s*\("
);
const PROCESS_SOURCE: &str = concat!(
    r"(?:[A-Za-z_][A-Za-z0-9_]*::)*Command::new\s*\([^;]*?\)\s*\.\s*",
    r"(?:output|status|spawn)\s*\("
);
const IGNORED_KINDS: &[&str] = &[
    "line_comment",
    "block_comment",
    "string_literal",
    "raw_string_literal",
    "char_literal",
];

static NETWORK_PATTERN: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(NETWORK_SOURCE).ok());
static PROCESS_PATTERN: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(PROCESS_SOURCE).ok());

pub(super) fn hits(parsed: &ParsedFile, items: &[Node<'_>]) -> Vec<Hit> {
    if !parsed.text.contains("lazy_static") {
        return Vec::new();
    }
    items
        .iter()
        .copied()
        .filter(|item| matches!(item.kind(), "macro_invocation" | "macro_invocation_item"))
        .filter(|item| lazy_macro(parsed, *item))
        .filter(|item| !excluded_scope(parsed, *item))
        .flat_map(|item| macro_hits(parsed, item))
        .collect()
}

fn lazy_macro(parsed: &ParsedFile, item: Node<'_>) -> bool {
    let Some(invocation) = macro_invocation(item) else {
        return false;
    };
    macro_name(parsed, invocation)
        && macro_body(invocation).is_some_and(|body| parsed.compact_text(Some(body)).contains("staticref"))
}

fn macro_invocation(item: Node<'_>) -> Option<Node<'_>> {
    if item.kind() == "macro_invocation" {
        return Some(item);
    }
    named_children(item)
        .into_iter()
        .find(|node| node.kind() == "macro_invocation")
}

fn macro_name(parsed: &ParsedFile, invocation: Node<'_>) -> bool {
    parsed
        .compact_text(invocation.child_by_field_name("macro"))
        .trim_start_matches("::")
        == "lazy_static"
}

fn macro_body(invocation: Node<'_>) -> Option<Node<'_>> {
    named_children(invocation)
        .into_iter()
        .find(|node| node.kind() == "token_tree")
}

fn macro_hits(parsed: &ParsedFile, item: Node<'_>) -> Vec<Hit> {
    let ignored = typed_subtree_nodes(item, IGNORED_KINDS);
    let code = code_text(parsed, item, &ignored);
    let mut hits = pattern_hits(parsed, item, &code, &NETWORK_PATTERN, NETWORK);
    hits.extend(pattern_hits(parsed, item, &code, &PROCESS_PATTERN, PROCESS));
    hits
}

fn ignored_ranges(text: &str, base: usize, ignored: &[Node<'_>]) -> Vec<(usize, usize)> {
    let mut ranges: Vec<(usize, usize)> = ignored
        .iter()
        .map(|node| {
            let start = node.start_byte().saturating_sub(base).min(text.len());
            let end = node.end_byte().saturating_sub(base).min(text.len());
            (start, end)
        })
        .filter(|(start, end)| start < end && text.is_char_boundary(*start) && text.is_char_boundary(*end))
        .collect();
    ranges.sort_unstable();
    ranges
}

fn push_blanked(output: &mut String, slice: &[u8]) {
    for &byte in slice {
        output.push(if byte == b'\n' { '\n' } else { ' ' });
    }
}

fn code_text(parsed: &ParsedFile, item: Node<'_>, ignored: &[Node<'_>]) -> String {
    let text = parsed.node_text(item);
    let mut output = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, end) in ignored_ranges(text, item.start_byte(), ignored) {
        if end <= cursor {
            continue;
        }
        let start = start.max(cursor);
        output.push_str(&text[cursor..start]);
        push_blanked(&mut output, &text.as_bytes()[start..end]);
        cursor = end;
    }
    output.push_str(&text[cursor..]);
    output
}

fn pattern_hits(parsed: &ParsedFile, item: Node<'_>, code: &str, pattern: &Option<Regex>, work: WorkSpec) -> Vec<Hit> {
    let Some(pattern) = pattern.as_ref() else {
        return Vec::new();
    };
    pattern
        .find_iter(code)
        .map(|found| {
            let start = item.start_byte() + found.start();
            (start, offset_line(parsed, start), work)
        })
        .collect()
}

fn offset_line(parsed: &ParsedFile, offset: usize) -> usize {
    parsed
        .text
        .get(..offset)
        .unwrap_or("")
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count()
        + 1
}
