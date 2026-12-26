use std::sync::LazyLock;

use rustc_hash::FxHashMap;
use tree_sitter::{Node, TreeCursor};

use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{Language, ParsedFile, is_in_rust_test_scope, kind_id_for, kind_name};

pub type RustUseBindings = FxHashMap<String, String>;

pub(super) struct RustKinds {
    pub(super) mod_item: u16,
    pub(super) use_declaration: u16,
    pub(super) use_as_clause: u16,
    pub(super) declaration_list: u16,
    pub(super) block: u16,
}

pub(super) fn rust_kinds() -> &'static RustKinds {
    static KINDS: LazyLock<RustKinds> = LazyLock::new(|| RustKinds {
        mod_item: kind_id_for(Language::Rust, "mod_item"),
        use_declaration: kind_id_for(Language::Rust, "use_declaration"),
        use_as_clause: kind_id_for(Language::Rust, "use_as_clause"),
        declaration_list: kind_id_for(Language::Rust, "declaration_list"),
        block: kind_id_for(Language::Rust, "block"),
    });
    &KINDS
}

#[derive(Debug, Clone, Copy)]
pub(super) struct UseScope {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) id: usize,
    pub(super) is_module: bool,
}

impl UseScope {
    pub(super) fn from_node(node: Node<'_>, is_module: bool) -> Self {
        Self {
            start: node.start_byte(),
            end: node.end_byte(),
            id: node.id(),
            is_module,
        }
    }
}

pub(super) struct ParentFrame {
    pub(super) id: usize,
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) kind_id: u16,
    pub(super) is_module: bool,
    pub(super) recorded_scope: bool,
}

impl ParentFrame {
    pub(super) fn root(node: Node<'_>) -> Self {
        Self {
            id: node.id(),
            start: node.start_byte(),
            end: node.end_byte(),
            kind_id: node.kind_id(),
            is_module: true,
            recorded_scope: true,
        }
    }

    pub(super) fn child(node: Node<'_>, is_module: bool) -> Self {
        Self {
            id: node.id(),
            start: node.start_byte(),
            end: node.end_byte(),
            kind_id: node.kind_id(),
            is_module,
            recorded_scope: is_module,
        }
    }

    pub(super) fn as_scope(&self) -> UseScope {
        UseScope {
            start: self.start,
            end: self.end,
            id: self.id,
            is_module: self.is_module,
        }
    }
}

#[inline]
pub(super) fn may_have_use_or_mod(text: &str) -> bool {
    text.contains("use") || text.contains("mod")
}

pub(super) fn advance_sibling_or_pop(cursor: &mut TreeCursor<'_>, stack: &mut Vec<ParentFrame>) -> bool {
    while !cursor.goto_next_sibling() {
        stack.pop();
        if stack.is_empty() || !cursor.goto_parent() {
            return false;
        }
    }
    true
}

pub fn is_module_container(node: Node<'_>) -> bool {
    let is_kind = |n: Node<'_>, kind: &str| kind_name(Language::Rust, n.kind_id()) == kind;
    is_kind(node, "source_file")
        || (is_kind(node, "declaration_list") && node.parent().is_some_and(|p| is_kind(p, "mod_item")))
}

pub fn collect_use_declaration(parsed: &ParsedFile, child: Node<'_>, bindings: &mut RustUseBindings) {
    if is_in_rust_test_scope(parsed, child) {
        return;
    }
    let Some(argument) = child_by_field_id(child, field_ids(Language::Rust).argument) else {
        return;
    };
    let mut prefix = Vec::new();
    collect_use(parsed, argument, &mut prefix, bindings);
}

fn collect_use_alias<'a>(parsed: &'a ParsedFile, node: Node<'_>, prefix: &mut Vec<&'a str>, out: &mut RustUseBindings) {
    let fields = field_ids(Language::Rust);
    let Some(path) = child_by_field_id(node, fields.path) else {
        return;
    };
    let Some(alias) = child_by_field_id(node, fields.alias) else {
        return;
    };
    let alias_name = parsed.node_text(alias).trim_start_matches("r#");
    if alias_name == "_" || alias_name.is_empty() {
        return;
    }
    if kind_name(Language::Rust, path.kind_id()) != "self" {
        push_path_segments(parsed, path, prefix);
    }
    if !prefix.is_empty() {
        out.insert(alias_name.to_string(), prefix.join("::"));
    }
}

fn collect_use_list<'a>(parsed: &'a ParsedFile, node: Node<'_>, prefix: &mut Vec<&'a str>, out: &mut RustUseBindings) {
    crate::syntax::splat::for_each_named_child(node, |child| collect_use(parsed, child, prefix, out));
}

fn collect_scoped_use_list<'a>(
    parsed: &'a ParsedFile,
    node: Node<'_>,
    prefix: &mut Vec<&'a str>,
    out: &mut RustUseBindings,
) {
    let fields = field_ids(Language::Rust);
    if let Some(path) = child_by_field_id(node, fields.path) {
        push_path_segments(parsed, path, prefix);
    }
    if let Some(list) = child_by_field_id(node, fields.list) {
        collect_use(parsed, list, prefix, out);
    }
}

fn collect_use<'a>(parsed: &'a ParsedFile, node: Node<'_>, prefix: &mut Vec<&'a str>, out: &mut RustUseBindings) {
    let base = prefix.len();
    match kind_name(Language::Rust, node.kind_id()) {
        "use_list" => collect_use_list(parsed, node, prefix, out),
        "scoped_use_list" => collect_scoped_use_list(parsed, node, prefix, out),
        "use_as_clause" => collect_use_alias(parsed, node, prefix, out),
        "self" => {
            if let Some(&last) = prefix.last() {
                out.insert(last.to_string(), prefix.join("::"));
            }
        }
        "use_wildcard" => {}
        _ => {
            push_path_segments(parsed, node, prefix);
            if let Some(&last) = prefix.last() {
                out.insert(last.to_string(), prefix.join("::"));
            }
        }
    }
    prefix.truncate(base);
}

fn push_path_segments<'a>(parsed: &'a ParsedFile, node: Node<'_>, segments: &mut Vec<&'a str>) {
    if kind_name(Language::Rust, node.kind_id()) == "scoped_identifier" {
        let fields = field_ids(Language::Rust);
        if let Some(path) = child_by_field_id(node, fields.path) {
            push_path_segments(parsed, path, segments);
        }
        if let Some(name) = child_by_field_id(node, fields.name) {
            push_path_segments(parsed, name, segments);
        }
        return;
    }
    let segment = parsed.node_text(node).trim_start_matches("r#").trim_start_matches("::");
    if !segment.is_empty() && (segments.is_empty() || segment != "self") {
        segments.push(segment);
    }
}
