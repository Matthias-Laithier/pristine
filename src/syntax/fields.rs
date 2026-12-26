use std::num::NonZeroU16;
use std::sync::LazyLock;

use tree_sitter::{Language as TsLanguage, Node};

use super::constants::Language;

macro_rules! define_fields {
    ($($field:ident : $name:literal),* $(,)?) => {
        pub struct FieldIds {
            $(pub $field: Option<NonZeroU16>,)*
        }

        impl FieldIds {
            fn from_ts(ts: &TsLanguage) -> Self {
                Self {
                    $($field: ts.field_id_for_name($name),)*
                }
            }

            #[inline]
            pub fn get(&self, name: &str) -> Option<Option<NonZeroU16>> {
                let id = match name {
                    $($name => self.$field,)*
                    _ => return None,
                };
                Some(id)
            }
        }
    };
}

define_fields! {
    name: "name",
    function: "function",
    arguments: "arguments",
    argument: "argument",
    left: "left",
    right: "right",
    body: "body",
    parameters: "parameters",
    parameter: "parameter",
    pattern: "pattern",
    value: "value",
    attribute: "attribute",
    object: "object",
    key: "key",
    alias: "alias",
    module_name: "module_name",
    declarator: "declarator",
    type_field: "type",
    condition: "condition",
    consequence: "consequence",
    alternative: "alternative",
    operator: "operator",
    expression: "expression",
    kind: "kind",
    source: "source",
    path: "path",
    list: "list",
    macro_field: "macro",
    declaration: "declaration",
    definition: "definition",
    property: "property",
    index: "index",
    constructor: "constructor",
    handler: "handler",
    superclasses: "superclasses",
    return_type: "return_type",
    field: "field",
}

struct FieldTable {
    ts: TsLanguage,
    ids: FieldIds,
}

fn table_for(language: Language) -> FieldTable {
    let ts = language.ts_language();
    let ids = FieldIds::from_ts(&ts);
    FieldTable { ts, ids }
}

fn field_tables() -> &'static [FieldTable; 5] {
    static TABLES: LazyLock<[FieldTable; 5]> = LazyLock::new(|| {
        [
            table_for(Language::Python),
            table_for(Language::TypeScript),
            table_for(Language::Tsx),
            table_for(Language::JavaScript),
            table_for(Language::Rust),
        ]
    });
    &TABLES
}

#[inline]
pub fn field_ids(language: Language) -> &'static FieldIds {
    &field_tables()[language as usize].ids
}

#[inline]
pub fn field_ids_for_node(node: Node<'_>) -> Option<&'static FieldIds> {
    let lang = node.language();
    field_tables()
        .iter()
        .find(|entry| entry.ts == *lang)
        .map(|entry| &entry.ids)
}

#[inline]
pub(crate) fn child_by_field_id<'a>(node: Node<'a>, id: Option<NonZeroU16>) -> Option<Node<'a>> {
    node.child_by_field_id(id?.get())
}

#[inline]
pub(crate) fn child_by_field_with_ids<'a>(node: Node<'a>, ids: &FieldIds, name: &str) -> Option<Node<'a>> {
    match ids.get(name) {
        Some(id) => child_by_field_id(node, id),
        None => node.child_by_field_name(name),
    }
}

#[inline]
pub(crate) fn child_by_field_cached<'a>(node: Node<'a>, name: &str) -> Option<Node<'a>> {
    let Some(ids) = field_ids_for_node(node) else {
        return node.child_by_field_name(name);
    };
    child_by_field_with_ids(node, ids, name)
}
