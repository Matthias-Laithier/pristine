mod build;

use std::num::NonZeroU16;
use std::sync::LazyLock;

use tree_sitter::{Node, TreeCursor};

pub const FLAG_BINDING_GROUP: u8 = 1 << 0;
pub const FLAG_PATTERN_GROUP: u8 = 1 << 1;
pub const FLAG_VALUE_PATTERN: u8 = 1 << 2;
pub const FLAG_CASE_PATTERN: u8 = 1 << 3;
pub const FLAG_AS_PATTERN_TARGET: u8 = 1 << 4;
pub const FLAG_KEYWORD_PATTERN: u8 = 1 << 5;
pub const FLAG_DICT_PATTERN: u8 = 1 << 6;
pub const FLAG_IF_CLAUSE: u8 = 1 << 7;

static PYTHON_SHAPES: LazyLock<PyShapeTable> = LazyLock::new(build::build_table);

#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PyTag {
    Generic = 0,
    Comment,
    Semicolon,
    Identifier,
    Attribute,
    KeywordArgument,
    String,
    ScopeStatement,
    NamedExpression,
    Function,
    Class,
    Decorated,
    Lambda,
    Assignment,
    AugmentedAssignment,
    AsPattern,
    CaseClause,
    RawName,
    Comprehension,
    Yield,
    ForStatement,
    WithStatement,
    ForInClause,
    ExceptClause,
}

pub struct PyFields {
    pub name: Option<NonZeroU16>,
    pub value: Option<NonZeroU16>,
    pub left: Option<NonZeroU16>,
    pub right: Option<NonZeroU16>,
    pub object: Option<NonZeroU16>,
    pub attribute: Option<NonZeroU16>,
    pub body: Option<NonZeroU16>,
    pub parameters: Option<NonZeroU16>,
    pub alias: Option<NonZeroU16>,
    pub definition: Option<NonZeroU16>,
    pub type_field: Option<NonZeroU16>,
    pub operator: Option<NonZeroU16>,
    pub key: Option<NonZeroU16>,
    pub return_type: Option<NonZeroU16>,
    pub superclasses: Option<NonZeroU16>,
}

pub struct PyShapeTable {
    pub(super) names: Box<[String]>,
    pub(super) tags: Box<[PyTag]>,
    pub(super) flags: Box<[u8]>,
    pub(super) is_leaf: Box<[bool]>,
    pub async_token: u16,
    pub from_token: u16,
    pub fields: PyFields,
}

impl PyShapeTable {
    #[inline]
    pub fn kind_name(&self, kind_id: u16) -> &str {
        self.names.get(kind_id as usize).map(String::as_str).unwrap_or("")
    }

    #[inline]
    pub fn tag(&self, kind_id: u16) -> PyTag {
        self.tags.get(kind_id as usize).copied().unwrap_or(PyTag::Generic)
    }

    #[inline]
    pub fn flags(&self, kind_id: u16) -> u8 {
        self.flags.get(kind_id as usize).copied().unwrap_or(0)
    }

    #[inline]
    pub fn is_leaf(&self, kind_id: u16) -> bool {
        self.is_leaf.get(kind_id as usize).copied().unwrap_or(false)
    }

    #[inline]
    pub fn child<'a>(&self, node: Node<'a>, field: Option<NonZeroU16>) -> Option<Node<'a>> {
        node.child_by_field_id(field?.get())
    }
}

#[inline]
pub fn python_shapes() -> &'static PyShapeTable {
    &PYTHON_SHAPES
}

pub fn has_unnamed_token(cursor: &mut TreeCursor<'_>, token_id: u16) -> bool {
    if token_id == 0 || !cursor.goto_first_child() {
        return false;
    }
    let mut found = false;
    loop {
        let child = cursor.node();
        if !child.is_named() && child.kind_id() == token_id {
            found = true;
            break;
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
    cursor.goto_parent();
    found
}
