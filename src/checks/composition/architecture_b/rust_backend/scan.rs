use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use memchr::memmem;
use tree_sitter::Node;

use super::ast::call_name;
use crate::syntax::{Language, ParsedFile, kind_id_for};

const RUST_SIGNALS: &[&str] = &[
    "axum",
    "actix_web",
    "rocket",
    "warp",
    ".route(",
    "#[get(",
    "#[post(",
    "#[put(",
    "#[patch(",
    "#[delete(",
    "std::env::var",
    "env::var",
];
const ROUTE_CALL_SIGNALS: &[&str] = &["route", "resource", "nest", "mount", "scope", "service"];
const SKIPPED_NAMES: [&str; 10] = [
    "line_comment",
    "block_comment",
    "doc_comment",
    "string_literal",
    "raw_string_literal",
    "use_declaration",
    "type_arguments",
    "type_parameters",
    "where_clause",
    "visibility_modifier",
];
const CONTAINER_NAMES: [&str; 4] = ["function_item", "impl_item", "mod_item", "block"];

struct BackendKinds {
    attribute_item: u16,
    call_expression: u16,
    skipped: [u16; 10],
    containers: [u16; 4],
}

fn kind_id(name: &str) -> u16 {
    kind_id_for(Language::Rust, name)
}

fn backend_kinds() -> &'static BackendKinds {
    static KINDS: LazyLock<BackendKinds> = LazyLock::new(|| BackendKinds {
        attribute_item: kind_id("attribute_item"),
        call_expression: kind_id("call_expression"),
        skipped: SKIPPED_NAMES.map(kind_id),
        containers: CONTAINER_NAMES.map(kind_id),
    });
    &KINDS
}

pub(super) fn has_rust_signal(text: &str) -> bool {
    static MATCHER: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(RUST_SIGNALS).ok());
    MATCHER
        .as_ref()
        .map_or_else(|| RUST_SIGNALS.iter().any(|s| text.contains(s)), |ac| ac.is_match(text))
}

fn has_route_call_signal(text: &str) -> bool {
    static MATCHER: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(ROUTE_CALL_SIGNALS).ok());
    MATCHER.as_ref().map_or_else(
        || ROUTE_CALL_SIGNALS.iter().any(|s| text.contains(s)),
        |ac| ac.is_match(text),
    )
}

pub(super) fn is_env_call_name(name: &str) -> bool {
    let stripped = name.strip_prefix("::").unwrap_or(name);
    stripped == "env::var" || stripped == "std::env::var"
}

fn is_route_call_name(name: &str) -> bool {
    matches!(
        name,
        "route" | "service" | "mount" | "nest" | "scope" | "web::scope" | "actix_web::web::scope"
    ) || name.ends_with("web::resource")
}

#[derive(Clone, Copy)]
struct ScanFlags {
    want_attr: bool,
    want_route_call: bool,
    want_env: bool,
}

impl ScanFlags {
    fn from_text(text: &str) -> Self {
        let bytes = text.as_bytes();
        Self {
            want_attr: memchr::memchr(b'/', bytes).is_some() && memchr::memchr(b'#', bytes).is_some(),
            want_route_call: has_route_call_signal(text),
            want_env: memmem::find(bytes, b"var").is_some(),
        }
    }

    fn is_empty(self) -> bool {
        !self.want_attr && !self.want_route_call && !self.want_env
    }
}

fn slice_may_have_attr(slice: &[u8]) -> bool {
    memchr::memchr(b'"', slice).is_some() && memchr::memchr(b'/', slice).is_some()
}

fn container_can_skip(slice: &[u8], flags: ScanFlags) -> bool {
    if flags.want_route_call {
        return false;
    }
    let may_attr = flags.want_attr && memchr::memchr(b'#', slice).is_some() && slice_may_have_attr(slice);
    let may_env = flags.want_env && memmem::find(slice, b"var").is_some();
    !may_attr && !may_env
}

fn maybe_push_call<'tree>(
    parsed: &'tree ParsedFile,
    node: Node<'tree>,
    flags: ScanFlags,
    calls: &mut Vec<Node<'tree>>,
) {
    let Some(name) = call_name(parsed, node) else {
        return;
    };
    if (flags.want_route_call && is_route_call_name(&name)) || (flags.want_env && is_env_call_name(&name)) {
        calls.push(node);
    }
}

fn visit_node<'tree>(
    parsed: &'tree ParsedFile,
    node: Node<'tree>,
    flags: ScanFlags,
    kinds: &BackendKinds,
    attrs: &mut Vec<Node<'tree>>,
    calls: &mut Vec<Node<'tree>>,
) -> bool {
    if !node.is_named() || node.child_count() == 0 {
        return false;
    }
    let id = node.kind_id();
    if kinds.skipped.contains(&id) {
        return false;
    }
    let slice = &parsed.bytes()[node.start_byte()..node.end_byte()];
    if id == kinds.attribute_item {
        if flags.want_attr && slice_may_have_attr(slice) {
            attrs.push(node);
        }
        return false;
    }
    if kinds.containers.contains(&id) && container_can_skip(slice, flags) {
        return false;
    }
    if id == kinds.call_expression {
        maybe_push_call(parsed, node, flags, calls);
    }
    true
}

pub(super) fn scan_candidates<'tree>(parsed: &'tree ParsedFile) -> (Vec<Node<'tree>>, Vec<Node<'tree>>) {
    let flags = ScanFlags::from_text(&parsed.text);
    if flags.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let kinds = backend_kinds();
    let (mut attrs, mut calls) = (Vec::new(), Vec::new());
    let mut cursor = parsed.root().walk();
    let mut descending = true;
    loop {
        if descending
            && visit_node(parsed, cursor.node(), flags, kinds, &mut attrs, &mut calls)
            && cursor.goto_first_child()
        {
            continue;
        }
        if cursor.goto_next_sibling() {
            descending = true;
            continue;
        }
        if !cursor.goto_parent() {
            break;
        }
        descending = false;
    }
    (attrs, calls)
}
