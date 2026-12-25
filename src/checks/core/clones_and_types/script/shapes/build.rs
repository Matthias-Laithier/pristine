use std::num::NonZeroU16;
use std::sync::OnceLock;

use crate::syntax::Language;
use crate::syntax::kinds::is_guaranteed_leaf;

use super::super::super::structural::{MINIMUM_FLAT_STATEMENTS, MINIMUM_STATEMENTS};
use super::{KIND_BOUNDARY, KIND_CONTROL_FLOW, KIND_LEAF, KIND_STATEMENT, classify, kind_flags};

pub enum ChildTag {
    None,
    Fixed(Box<[u8]>),
    Leaf(Box<[u8]>),
    Branch(Box<[u8]>),
}

#[derive(Default)]
pub(in super::super) struct Complexity {
    statements: usize,
    has_branch: bool,
    pub(super) boundary_depth: usize,
}

impl Complexity {
    pub(in super::super) fn record(&mut self, flags: u32) {
        if self.boundary_depth != 0 {
            return;
        }
        if flags & KIND_STATEMENT != 0 {
            self.statements += 1;
        }
        if flags & KIND_CONTROL_FLOW != 0 {
            self.has_branch = true;
        }
    }

    pub(in super::super) fn qualified(&self) -> bool {
        (self.has_branch && self.statements >= MINIMUM_STATEMENTS) || self.statements >= MINIMUM_FLAT_STATEMENTS
    }
}

pub struct ShapeTable {
    tags: Vec<ChildTag>,
    flags: Vec<u32>,
    names: Vec<String>,
    stmt_block_id: i32,
    stmt_tag: Vec<u8>,
    pub field_name: Option<NonZeroU16>,
    pub field_parameter: Option<NonZeroU16>,
    pub field_parameters: Option<NonZeroU16>,
    pub field_body: Option<NonZeroU16>,
    pub field_left: Option<NonZeroU16>,
    pub field_key: Option<NonZeroU16>,
    pub field_value: Option<NonZeroU16>,
    pub field_pattern: Option<NonZeroU16>,
    pub field_kind: Option<NonZeroU16>,
}

impl ShapeTable {
    pub fn flags(&self, kind_id: u16) -> u32 {
        self.flags.get(kind_id as usize).copied().unwrap_or(0)
    }

    pub fn kind_name(&self, kind_id: u16) -> &str {
        self.names.get(kind_id as usize).map(String::as_str).unwrap_or("")
    }

    pub(super) fn block_id(&self) -> i32 {
        self.stmt_block_id
    }

    pub(super) fn statement_tag(&self) -> &[u8] {
        &self.stmt_tag
    }

    pub(in super::super) fn child_tag(&self, kind_id: usize) -> &ChildTag {
        self.tags.get(kind_id).unwrap_or(&ChildTag::None)
    }
}

pub fn table_for(language: Language) -> &'static ShapeTable {
    table_lock(language).get_or_init(|| build_table(language))
}

fn table_lock(language: Language) -> &'static OnceLock<ShapeTable> {
    static PYTHON: OnceLock<ShapeTable> = OnceLock::new();
    static TYPESCRIPT: OnceLock<ShapeTable> = OnceLock::new();
    static TSX: OnceLock<ShapeTable> = OnceLock::new();
    static JAVASCRIPT: OnceLock<ShapeTable> = OnceLock::new();
    static RUST: OnceLock<ShapeTable> = OnceLock::new();
    match language {
        Language::Python => &PYTHON,
        Language::TypeScript => &TYPESCRIPT,
        Language::Tsx => &TSX,
        Language::JavaScript => &JAVASCRIPT,
        Language::Rust => &RUST,
    }
}

fn build_table(language: Language) -> ShapeTable {
    let ts_language = language.ts_language();
    let count = ts_language.node_kind_count();
    let mut table = ShapeTable {
        tags: (0..count).map(|_| ChildTag::None).collect(),
        flags: vec![0u32; count],
        names: kind_names(&ts_language, count),
        stmt_block_id: -1,
        stmt_tag: Vec::new(),
        field_name: ts_language.field_id_for_name("name"),
        field_parameter: ts_language.field_id_for_name("parameter"),
        field_parameters: ts_language.field_id_for_name("parameters"),
        field_body: ts_language.field_id_for_name("body"),
        field_left: ts_language.field_id_for_name("left"),
        field_key: ts_language.field_id_for_name("key"),
        field_value: ts_language.field_id_for_name("value"),
        field_pattern: ts_language.field_id_for_name("pattern"),
        field_kind: ts_language.field_id_for_name("kind"),
    };
    classify_kinds(language, &ts_language, &mut table);
    let found = ts_language.id_for_node_kind("statement_block", true);
    table.stmt_block_id = if found == 0 { -1 } else { i32::from(found) };
    table.stmt_tag = block_tag(&table.tags, table.stmt_block_id);
    table.names.shrink_to_fit();
    table
}

fn kind_names(language: &tree_sitter::Language, count: usize) -> Vec<String> {
    (0..count)
        .map(|kind_id| {
            language
                .node_kind_for_id(kind_id as u16)
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

fn classify_kinds(lang: Language, language: &tree_sitter::Language, table: &mut ShapeTable) {
    let leaf_non_meta = KIND_STATEMENT | KIND_CONTROL_FLOW | KIND_BOUNDARY;
    for kind_id in 0..table.flags.len() {
        let Some(kind) = language.node_kind_for_id(kind_id as u16) else {
            continue;
        };
        let leaf = if is_guaranteed_leaf(lang, kind_id as u16) {
            KIND_LEAF
        } else {
            0
        };
        let flags = kind_flags(kind) | leaf;
        table.flags[kind_id] = flags;
        table.tags[kind_id] = match classify(language, kind_id as u16, kind) {
            ChildTag::Branch(bytes) if leaf != 0 && flags & leaf_non_meta == 0 => ChildTag::Leaf(bytes),
            other => other,
        };
    }
}

fn block_tag(tags: &[ChildTag], stmt_block_id: i32) -> Vec<u8> {
    if stmt_block_id < 0 {
        return b"(statement_block\x00".to_vec();
    }
    match tags.get(stmt_block_id as usize) {
        Some(ChildTag::Branch(tag)) => tag.to_vec(),
        _ => b"(statement_block\x00".to_vec(),
    }
}
