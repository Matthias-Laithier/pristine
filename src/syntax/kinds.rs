use std::path::Path;
use std::sync::LazyLock;

use rustc_hash::FxHashMap;
use tree_sitter::{Language as TsLanguage, Node};

const LEAF_NAMED: &str = "boolean_literal char_literal comment crate ellipsis escape_sequence \
    false field_identifier float float_literal identifier integer integer_literal jsx_text \
    metavariable mutable_specifier none null number primitive_type private_property_identifier \
    property_identifier regex_flags regex_pattern self shorthand_field_identifier \
    shorthand_property_identifier shorthand_property_identifier_pattern statement_identifier \
    string_end string_fragment string_start super this true type_conversion type_identifier \
    undefined";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    Python,
    TypeScript,
    Tsx,
    JavaScript,
    Rust,
}

impl Language {
    const EXTENSION_GROUPS: &'static [(&'static [&'static str], Self)] = &[
        (&["py", "pyi"], Self::Python),
        (&["ts", "mts", "cts"], Self::TypeScript),
        (&["tsx"], Self::Tsx),
        (&["js", "jsx", "mjs", "cjs"], Self::JavaScript),
        (&["rs"], Self::Rust),
    ];

    pub fn from_path(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?;
        Self::EXTENSION_GROUPS
            .iter()
            .find(|(suffixes, _)| suffixes.iter().any(|suffix| extension.eq_ignore_ascii_case(suffix)))
            .map(|(_, language)| *language)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::TypeScript => "typescript",
            Self::Tsx => "tsx",
            Self::JavaScript => "javascript",
            Self::Rust => "rust",
        }
    }

    pub const fn is_script(self) -> bool {
        matches!(self, Self::TypeScript | Self::Tsx | Self::JavaScript)
    }

    pub const fn is_rust(self) -> bool {
        matches!(self, Self::Rust)
    }

    pub fn ts_language(self) -> TsLanguage {
        match self {
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
        }
    }
}

pub(crate) struct KindTable {
    ts: TsLanguage,
    names: Vec<String>,
    named_ids: FxHashMap<String, u16>,
    is_leaf: Vec<bool>,
}

impl KindTable {
    fn for_language(language: Language) -> Self {
        let ts = language.ts_language();
        let count = ts.node_kind_count();
        let mut names = Vec::with_capacity(count);
        let mut named_ids = FxHashMap::with_capacity_and_hasher(count, Default::default());
        let mut is_leaf = Vec::with_capacity(count);
        for id in 0..count {
            let kind_id = id as u16;
            let name = ts.node_kind_for_id(kind_id).unwrap_or("");
            names.push(name.to_string());
            is_leaf.push(is_leaf_kind(&ts, kind_id, name));
            let is_named = kind_id != 0 && !name.is_empty() && ts.node_kind_is_named(kind_id);
            let canonical = if is_named { ts.id_for_node_kind(name, true) } else { 0 };
            if canonical != 0 {
                named_ids.entry(name.to_string()).or_insert(canonical);
            }
        }
        Self {
            ts,
            names,
            named_ids,
            is_leaf,
        }
    }

    #[inline]
    pub(crate) fn named_id(&self, kind: &str) -> u16 {
        self.named_ids.get(kind).copied().unwrap_or(0)
    }

    #[inline]
    pub(crate) fn name_for(&self, id: u16) -> &str {
        self.names.get(id as usize).map_or("", String::as_str)
    }

    #[inline]
    pub(crate) fn is_leaf(&self, id: u16) -> bool {
        self.is_leaf.get(id as usize).copied().unwrap_or(false)
    }
}

fn is_leaf_kind(ts: &TsLanguage, id: u16, name: &str) -> bool {
    if id == 0 || name.is_empty() {
        return false;
    }
    if !ts.node_kind_is_named(id) {
        return ts.node_kind_is_visible(id) && !name.starts_with('_') && !name.contains(' ') && name != "end";
    }
    LEAF_NAMED.split(' ').any(|entry| entry == name)
}

fn kind_tables() -> &'static [KindTable; 5] {
    use Language::{JavaScript, Python, Rust, Tsx, TypeScript};
    static TABLES: LazyLock<[KindTable; 5]> =
        LazyLock::new(|| [Python, TypeScript, Tsx, JavaScript, Rust].map(KindTable::for_language));
    &TABLES
}

#[inline]
pub(crate) fn kind_table(language: Language) -> &'static KindTable {
    &kind_tables()[language as usize]
}

#[inline]
pub(crate) fn kind_table_for_ts(ts: &TsLanguage) -> Option<&'static KindTable> {
    kind_tables().iter().find(|entry| entry.ts == *ts)
}

#[inline]
pub fn kind_id_for(language: Language, kind: &str) -> u16 {
    kind_table(language).named_id(kind)
}

#[inline]
pub fn kind_name(language: Language, id: u16) -> &'static str {
    kind_table(language).name_for(id)
}

#[inline]
pub fn is_guaranteed_leaf(language: Language, id: u16) -> bool {
    kind_table(language).is_leaf(id)
}

#[inline]
pub(crate) fn named_id_for_ts(ts: &TsLanguage, kind: &str) -> u16 {
    kind_table_for_ts(ts).map_or_else(|| ts.id_for_node_kind(kind, true), |table| table.named_id(kind))
}

#[inline]
pub(crate) fn kind_name_for_node<'a>(node: Node<'a>) -> &'a str {
    let language = node.language();
    kind_table_for_ts(&language).map_or_else(|| node.kind(), |table| table.name_for(node.kind_id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_kind(language: Language, ts: &TsLanguage, id: u16) {
        let expected = ts.node_kind_for_id(id).unwrap_or("");
        assert_eq!(kind_name(language, id), expected);
        if id != 0 && ts.node_kind_is_named(id) && !expected.is_empty() {
            let want = ts.id_for_node_kind(expected, true);
            assert_eq!(kind_id_for(language, expected), want);
            assert_eq!(named_id_for_ts(ts, expected), want);
        }
    }

    #[test]
    fn kind_tables_match_tree_sitter_for_all_languages() {
        use Language::{JavaScript, Python, Rust, Tsx, TypeScript};
        for language in [Python, TypeScript, Tsx, JavaScript, Rust] {
            let ts = language.ts_language();
            assert!(kind_table_for_ts(&ts).is_some());
            (0..ts.node_kind_count()).for_each(|id| check_kind(language, &ts, id as u16));
            assert_eq!(kind_id_for(language, "__missing__"), 0);
            assert_eq!(kind_name(language, u16::MAX), "");
            assert!(!is_guaranteed_leaf(language, 0) && !is_guaranteed_leaf(language, u16::MAX));
        }
    }
}
