use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::{Node, Tree};

use super::literals::{EVENT_VALUE_PATTERN, HitIndices, ROUTE_VALUE_PATTERN, record_hit};
use crate::reports::outcomes::ContractHit;
use crate::syntax::{Language, is_rust_test_attribute, line_of, node_text, parse_tree};

static ROUTE_VALUE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(&format!(r"\A(?:{})\z", ROUTE_VALUE_PATTERN)).ok());
static EVENT_VALUE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(&format!(r"\A(?:{})\z", EVENT_VALUE_PATTERN)).ok());

#[derive(Clone, Copy)]
enum ChildCtx {
    None,
    Call(&'static str, usize),
    Attr(usize),
    AttrArgs(usize),
    FirstArg(&'static str, usize),
}

struct Collector<'a> {
    text: &'a str,
    has_inner: bool,
    found: Vec<ContractHit>,
    indices: HitIndices<'a>,
}

pub(super) fn extract(text: &str) -> Vec<ContractHit> {
    if !has_marker(text) {
        return Vec::new();
    }
    let Some(tree) = parse_tree(Language::Rust, text.as_bytes()) else {
        return Vec::new();
    };
    extract_with_tree(text, &tree)
}

pub(super) fn extract_with_tree(text: &str, tree: &Tree) -> Vec<ContractHit> {
    if !has_marker(text) {
        return Vec::new();
    }
    let mut collector = Collector {
        text,
        has_inner: text.contains("#!["),
        found: Vec::new(),
        indices: HitIndices::default(),
    };
    collector.visit(tree.root_node(), ChildCtx::None);
    collector.found
}

fn has_marker(text: &str) -> bool {
    text.contains("/api/")
        || text.contains("/v")
        || ["emit", "publish", "subscribe"].iter().any(|name| text.contains(*name))
}

impl<'a> Collector<'a> {
    fn visit(&mut self, node: Node<'_>, ctx: ChildCtx) {
        let kind = node.kind();
        if matches!(kind, "string_literal" | "raw_string_literal") {
            if let ChildCtx::FirstArg(hit_kind, line) = ctx {
                self.collect_literal(node, hit_kind, line);
            }
            return;
        }
        if is_test_module(self.text, node) || (self.has_inner && has_inner_test_attr(self.text, node)) {
            return;
        }
        if node.named_child_count() == 0 {
            return;
        }
        let child_ctx = next_child_ctx(self.text, node, kind, ctx);
        let first_ctx = first_child_ctx(kind, ctx);
        self.walk_children(node, child_ctx, first_ctx);
    }

    fn walk_children(&mut self, node: Node<'_>, child_ctx: ChildCtx, first_ctx: Option<ChildCtx>) {
        let mut cursor = node.walk();
        let mut pending_test = false;
        let mut first = true;
        for child in node.named_children(&mut cursor) {
            let ctx = if first {
                first_ctx.unwrap_or(child_ctx)
            } else {
                child_ctx
            };
            first = false;
            let skipped = pending_test;
            pending_test = child.kind() == "attribute_item"
                && (pending_test || is_rust_test_attribute(node_text(self.text, child)));
            if !skipped {
                self.visit(child, ctx);
            }
        }
    }

    fn collect_literal(&mut self, node: Node<'_>, kind: &'static str, line: usize) {
        if let Some(value) = string_value(self.text, node)
            && valid_value(kind, value)
        {
            record_hit(&mut self.found, &mut self.indices, kind, value, line);
        }
    }
}

fn next_child_ctx(text: &str, node: Node<'_>, kind: &str, ctx: ChildCtx) -> ChildCtx {
    match kind {
        "call_expression" => call_hit_kind(text, node).map_or(ChildCtx::None, |hit| ChildCtx::Call(hit, line_of(node))),
        "attribute_item" | "inner_attribute_item" => ChildCtx::Attr(line_of(node)),
        "attribute" => match ctx {
            ChildCtx::Attr(line) if is_route_attribute(text, node) => ChildCtx::AttrArgs(line),
            _ => ChildCtx::None,
        },
        _ => ChildCtx::None,
    }
}

fn first_child_ctx(kind: &str, ctx: ChildCtx) -> Option<ChildCtx> {
    match (kind, ctx) {
        ("arguments", ChildCtx::Call(hit, line)) => Some(ChildCtx::FirstArg(hit, line)),
        ("token_tree", ChildCtx::AttrArgs(line)) => Some(ChildCtx::FirstArg("route", line)),
        _ => None,
    }
}

fn string_value<'a>(text: &'a str, node: Node<'_>) -> Option<&'a str> {
    if node.named_child_count() != 1 {
        return None;
    }
    let content = node.named_child(0)?;
    (content.kind() == "string_content").then(|| node_text(text, content))
}

fn call_hit_kind(text: &str, call: Node<'_>) -> Option<&'static str> {
    let function = call.child_by_field_name("function")?;
    match callee_name(text, function) {
        "get" | "post" | "put" | "patch" | "delete" | "route" | "fetch" => Some("route"),
        "emit" | "publish" | "subscribe" => Some("event"),
        _ => None,
    }
}

fn is_route_attribute(text: &str, attribute: Node<'_>) -> bool {
    let Some(name) = (attribute.named_child_count() > 0)
        .then(|| attribute.named_child(0))
        .flatten()
    else {
        return false;
    };
    matches!(
        callee_name(text, name),
        "get" | "post" | "put" | "patch" | "delete" | "route"
    )
}

fn callee_name<'a>(text: &'a str, node: Node<'_>) -> &'a str {
    let named = match node.kind() {
        "field_expression" => node.child_by_field_name("field"),
        "scoped_identifier" => node.child_by_field_name("name"),
        _ => Some(node),
    };
    named.map_or("", |found| node_text(text, found))
}

fn valid_value(kind: &str, value: &str) -> bool {
    let pattern = match kind {
        "route" => &ROUTE_VALUE,
        "event" => &EVENT_VALUE,
        _ => return false,
    };
    pattern.as_ref().is_some_and(|regex| regex.is_match(value))
}

fn has_inner_test_attr(text: &str, node: Node<'_>) -> bool {
    if !matches!(
        node.kind(),
        "source_file" | "declaration_list" | "block" | "match_block" | "field_declaration_list" | "enum_variant_list"
    ) {
        return false;
    }
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .any(|child| child.kind() == "inner_attribute_item" && is_rust_test_attribute(node_text(text, child)))
}

fn is_test_module(text: &str, node: Node<'_>) -> bool {
    node.kind() == "mod_item"
        && node
            .child_by_field_name("name")
            .is_some_and(|name| matches!(node_text(text, name), "test" | "tests"))
}
