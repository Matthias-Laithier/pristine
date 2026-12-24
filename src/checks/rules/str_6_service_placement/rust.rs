use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use tree_sitter::{Node, TreeCursor};

use crate::clients::tables::ClientImport;
use crate::syntax::{ParsedFile, is_in_rust_test_scope, line_of};

const RUST_CLIENT_CRATES: &[&str] = &[
    "async_openai",
    "diesel",
    "hyper",
    "lapin",
    "lettre",
    "mongodb",
    "postgres",
    "rdkafka",
    "redis",
    "reqwest",
    "rusqlite",
    "sqlx",
    "surf",
    "tokio_postgres",
    "tonic",
    "ureq",
];
const RUST_CLIENT_PREFIXES: &[&str] = &["aws_sdk_", "google_cloud_"];

static RUST_CLIENT_MATCHER: LazyLock<Option<WordMatcher>> = LazyLock::new(|| {
    let mut patterns: Vec<(&str, bool, bool)> = RUST_CLIENT_CRATES.iter().map(|name| (*name, true, true)).collect();
    patterns.extend(RUST_CLIENT_PREFIXES.iter().map(|name| (*name, true, false)));
    WordMatcher::new(&patterns)
});

pub(super) struct WordMatcher {
    ac: AhoCorasick,
    bounds: Vec<(bool, bool)>,
}

impl WordMatcher {
    pub(super) fn new(patterns: &[(&str, bool, bool)]) -> Option<Self> {
        let ac = AhoCorasick::new(patterns.iter().map(|(pattern, _, _)| *pattern)).ok()?;
        let bounds = patterns.iter().map(|(_, lead, trail)| (*lead, *trail)).collect();
        Some(Self { ac, bounds })
    }

    pub(super) fn is_match(&self, text: &str) -> bool {
        self.ac.find_overlapping_iter(text).any(|mat| {
            let (lead, trail) = self.bounds[mat.pattern().as_usize()];
            let left_ok = !lead || !is_word_char(text[..mat.start()].chars().next_back());
            let right_ok = !trail || !is_word_char(text[mat.end()..].chars().next());
            left_ok && right_ok
        })
    }
}

fn is_word_char(ch: Option<char>) -> bool {
    ch.is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
}

fn mentions_rust_client(text: &str) -> bool {
    RUST_CLIENT_MATCHER
        .as_ref()
        .is_none_or(|matcher| matcher.is_match(text))
}

fn rust_client_crate(argument: &str) -> Option<String> {
    let first = argument.trim().trim_start_matches("::").split("::").next()?.trim();
    let known =
        RUST_CLIENT_CRATES.contains(&first) || RUST_CLIENT_PREFIXES.iter().any(|prefix| first.starts_with(*prefix));
    known.then(|| first.to_string())
}

fn is_skipped_kind(kind: &str) -> bool {
    matches!(
        kind,
        "struct_item"
            | "enum_item"
            | "union_item"
            | "type_item"
            | "macro_invocation"
            | "macro_definition"
            | "attribute_item"
            | "inner_attribute_item"
            | "line_comment"
            | "block_comment"
            | "doc_comment"
            | "string_literal"
            | "raw_string_literal"
            | "extern_crate_declaration"
            | "foreign_mod_item"
    )
}

fn advance_cursor(cursor: &mut TreeCursor<'_>) -> bool {
    loop {
        if cursor.goto_next_sibling() {
            return true;
        }
        if !cursor.goto_parent() {
            return false;
        }
    }
}

fn visit_node(parsed: &ParsedFile, node: Node<'_>, out: &mut Vec<ClientImport>) -> bool {
    if node.child_count() == 0 {
        return false;
    }
    match node.kind() {
        "use_declaration" => {
            if let Some(argument) = node.child_by_field_name("argument")
                && let Some(client) = rust_client_crate(parsed.node_text(argument))
                && !is_in_rust_test_scope(parsed, node)
            {
                out.push(ClientImport {
                    line: line_of(node),
                    client,
                });
            }
            false
        }
        "mod_item" => !is_in_rust_test_scope(parsed, node) && parsed.node_text(node).contains("use"),
        "function_item" | "impl_item" | "trait_item" => parsed.node_text(node).contains("use"),
        kind if is_skipped_kind(kind) => false,
        _ => true,
    }
}

pub(super) fn rust_clients(parsed: &ParsedFile) -> Vec<ClientImport> {
    if !parsed.text.contains("use") || !mentions_rust_client(&parsed.text) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut cursor = parsed.tree.root_node().walk();
    loop {
        if visit_node(parsed, cursor.node(), &mut out) && cursor.goto_first_child() {
            continue;
        }
        if !advance_cursor(&mut cursor) {
            break;
        }
    }
    out
}
