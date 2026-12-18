use std::sync::OnceLock;

use crate::syntax::Language;

use super::{classify, kind_flags};

pub struct ShapeTable {
    fixed: Vec<Option<Box<[u8]>>>,
    leaf: Vec<Option<Box<[u8]>>>,
    branch: Vec<Option<Box<[u8]>>>,
    flags: Vec<u32>,
    names: Vec<String>,
    stmt_block_id: i32,
    stmt_tag: Vec<u8>,
}

#[derive(Clone, Copy)]
pub(super) enum TagRef {
    Fixed(usize),
    Leaf(usize),
    Branch(usize),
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

    pub(super) fn child_tag(&self, kind_id: usize) -> Option<TagRef> {
        if matches!(self.fixed.get(kind_id), Some(Some(_))) {
            return Some(TagRef::Fixed(kind_id));
        }
        if matches!(self.leaf.get(kind_id), Some(Some(_))) {
            return Some(TagRef::Leaf(kind_id));
        }
        if matches!(self.branch.get(kind_id), Some(Some(_))) {
            return Some(TagRef::Branch(kind_id));
        }
        None
    }

    pub(super) fn tag(&self, reference: TagRef) -> &[u8] {
        match reference {
            TagRef::Fixed(index) => self.fixed[index].as_deref().unwrap_or_default(),
            TagRef::Leaf(index) => self.leaf[index].as_deref().unwrap_or_default(),
            TagRef::Branch(index) => self.branch[index].as_deref().unwrap_or_default(),
        }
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
        fixed: vec![None; count],
        leaf: vec![None; count],
        branch: vec![None; count],
        flags: vec![0u32; count],
        names: kind_names(&ts_language, count),
        stmt_block_id: -1,
        stmt_tag: Vec::new(),
    };
    classify_kinds(&ts_language, &mut table);
    let found = ts_language.id_for_node_kind("statement_block", true);
    table.stmt_block_id = if found == 0 { -1 } else { i32::from(found) };
    table.stmt_tag = block_tag(&table.branch, table.stmt_block_id);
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

fn classify_kinds(language: &tree_sitter::Language, table: &mut ShapeTable) {
    for kind_id in 0..table.flags.len() {
        let Some(kind) = language.node_kind_for_id(kind_id as u16) else {
            continue;
        };
        table.flags[kind_id] = kind_flags(kind);
        let (fixed_tag, leaf_tag, branch_tag) = classify(language, kind_id as u16, kind);
        table.fixed[kind_id] = fixed_tag;
        table.leaf[kind_id] = leaf_tag;
        table.branch[kind_id] = branch_tag;
    }
}

fn block_tag(branch: &[Option<Box<[u8]>>], stmt_block_id: i32) -> Vec<u8> {
    if stmt_block_id < 0 {
        return b"(statement_block\x00".to_vec();
    }
    branch
        .get(stmt_block_id as usize)
        .and_then(|tag| tag.as_ref())
        .map(|tag| tag.to_vec())
        .unwrap_or_else(|| b"(statement_block\x00".to_vec())
}
