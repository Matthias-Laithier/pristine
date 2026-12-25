use std::num::NonZeroU16;
use std::sync::LazyLock;

use tree_sitter::{Node, TreeCursor};

use crate::checks::core::placement::cohesion::shared::Set;
use crate::checks::core::placement::common::is_plain_identifier;
use crate::syntax::fields::field_ids;
use crate::syntax::kinds::kind_table;
use crate::syntax::{Language, ParsedFile};

const MUTATION_TARGET_KINDS: &[&str] = &["attribute", "subscript", "member_expression", "subscript_expression"];

pub(super) struct AttrMeta {
    pub(super) kind_id: u16,
    pub(super) field_id: Option<NonZeroU16>,
    pub(super) ident_id: u16,
    pub(super) name_field: Option<NonZeroU16>,
    pub(super) left_field: Option<NonZeroU16>,
    pub(super) alias_field: Option<NonZeroU16>,
    is_ident: Box<[bool]>,
    is_mutation_target: Box<[bool]>,
    language: Language,
}

impl AttrMeta {
    fn build(language: Language) -> Self {
        let ts = language.ts_language();
        let fields = field_ids(language);
        let count = ts.node_kind_count();
        let mut is_ident = vec![false; count];
        let mut is_mutation_target = vec![false; count];
        for id in 0..count {
            if let Some(kind) = ts.node_kind_for_id(id as u16) {
                is_ident[id] = kind.contains("identifier");
                is_mutation_target[id] = MUTATION_TARGET_KINDS.contains(&kind);
            }
        }
        Self {
            kind_id: ts.id_for_node_kind("attribute", true),
            field_id: fields.attribute,
            ident_id: ts.id_for_node_kind("identifier", true),
            name_field: fields.name,
            left_field: fields.left,
            alias_field: ts.field_id_for_name("alias"),
            is_ident: is_ident.into_boxed_slice(),
            is_mutation_target: is_mutation_target.into_boxed_slice(),
            language,
        }
    }

    pub(super) fn for_language(language: Language) -> &'static Self {
        static TABLES: LazyLock<[AttrMeta; 5]> = LazyLock::new(|| {
            [
                AttrMeta::build(Language::Python),
                AttrMeta::build(Language::TypeScript),
                AttrMeta::build(Language::Tsx),
                AttrMeta::build(Language::JavaScript),
                AttrMeta::build(Language::Rust),
            ]
        });
        &TABLES[language as usize]
    }

    pub(super) fn is_ident_kind(&self, id: u16) -> bool {
        self.is_ident.get(id as usize).copied().unwrap_or(false)
    }

    pub(super) fn is_mutation_target_kind(&self, id: u16) -> bool {
        self.is_mutation_target.get(id as usize).copied().unwrap_or(false)
    }

    pub(super) fn is_attr_node(&self, id: u16) -> bool {
        self.kind_id != 0 && self.field_id.is_some() && id == self.kind_id
    }

    pub(super) fn is_leaf(&self, id: u16) -> bool {
        kind_table(self.language).is_leaf(id)
    }
}

fn insert_if_match(child: Node<'_>, parsed: &ParsedFile, names: Option<&Set>, found: &mut Set) {
    let name = parsed.node_text(child);
    if names.is_none_or(|names| names.contains(name)) {
        found.insert(name.to_string());
    }
}

pub(super) fn first_named_child(cursor: &mut TreeCursor<'_>) -> bool {
    if !cursor.goto_first_child() {
        return false;
    }
    while !cursor.node().is_named() {
        if !cursor.goto_next_sibling() {
            cursor.goto_parent();
            return false;
        }
    }
    true
}

fn next_named_sibling(cursor: &mut TreeCursor<'_>) -> bool {
    while cursor.goto_next_sibling() {
        if cursor.node().is_named() {
            return true;
        }
    }
    false
}

pub(super) fn next_named_sibling_or_parent(cursor: &mut TreeCursor<'_>, depth: &mut usize) -> bool {
    while *depth > 0 {
        if next_named_sibling(cursor) {
            return true;
        }
        if !cursor.goto_parent() {
            return false;
        }
        *depth -= 1;
    }
    false
}

fn is_current_attr_field(cursor: &TreeCursor<'_>, meta: &AttrMeta) -> bool {
    cursor.field_id() == meta.field_id && cursor.node().parent().is_some_and(|p| meta.is_attr_node(p.kind_id()))
}

fn walk_identifiers(node: Node<'_>, parsed: &ParsedFile, meta: &AttrMeta, names: Option<&Set>, found: &mut Set) {
    let mut cursor = node.walk();
    let (mut depth, mut is_attr_field) = (0usize, false);
    loop {
        let current = cursor.node();
        let kind_id = current.kind_id();
        if !is_attr_field && (kind_id == meta.ident_id || meta.is_ident_kind(kind_id)) {
            insert_if_match(current, parsed, names, found);
        }
        let parent_is_attr = meta.is_attr_node(kind_id);
        if !meta.is_leaf(kind_id) && first_named_child(&mut cursor) {
            depth += 1;
            is_attr_field = parent_is_attr && cursor.field_id() == meta.field_id;
            continue;
        }
        if !next_named_sibling_or_parent(&mut cursor, &mut depth) {
            return;
        }
        is_attr_field = is_current_attr_field(&cursor, meta);
    }
}

pub(super) fn collect_identifiers_into(node: Node<'_>, parsed: &ParsedFile, names: Option<&Set>, found: &mut Set) {
    let meta = AttrMeta::for_language(parsed.language);
    if meta.is_leaf(node.kind_id()) {
        let root_skip = meta.kind_id != 0 && meta.is_ident_kind(node.kind_id()) && !is_plain_identifier(node);
        if !root_skip && meta.is_ident_kind(node.kind_id()) {
            insert_if_match(node, parsed, names, found);
        }
        return;
    }
    walk_identifiers(node, parsed, meta, names, found);
}

pub(super) fn collect_identifiers(node: Node<'_>, parsed: &ParsedFile, names: Option<&Set>) -> Set {
    let mut found = Set::default();
    collect_identifiers_into(node, parsed, names, &mut found);
    found
}
