use std::sync::LazyLock;

use tree_sitter::Language as TsLanguage;

use crate::syntax::{ANONYMOUS_FUNCTION_KINDS, IF_KINDS, Language, NAMED_FUNCTION_KINDS};

use super::RUST_SCOPE_KINDS;

fn kind_ids(ts: &TsLanguage, names: &[&str]) -> Vec<u16> {
    names
        .iter()
        .map(|name| ts.id_for_node_kind(name, true))
        .filter(|&id| id != 0)
        .collect()
}

pub(super) struct KindIds {
    pub(super) named_fn: Vec<u16>,
    pub(super) anon_fn: Vec<u16>,
    pub(super) rust_scope: Vec<u16>,
    pub(super) if_kinds: Vec<u16>,
}

impl KindIds {
    fn build(language: Language) -> Self {
        let ts = language.ts_language();
        Self {
            named_fn: kind_ids(&ts, NAMED_FUNCTION_KINDS),
            anon_fn: kind_ids(&ts, ANONYMOUS_FUNCTION_KINDS),
            rust_scope: if language == Language::Rust {
                kind_ids(&ts, RUST_SCOPE_KINDS)
            } else {
                Vec::new()
            },
            if_kinds: kind_ids(&ts, IF_KINDS),
        }
    }

    pub(super) fn for_language(language: Language) -> &'static Self {
        static TABLES: LazyLock<[KindIds; 5]> = LazyLock::new(|| {
            [
                KindIds::build(Language::Python),
                KindIds::build(Language::TypeScript),
                KindIds::build(Language::Tsx),
                KindIds::build(Language::JavaScript),
                KindIds::build(Language::Rust),
            ]
        });
        &TABLES[language as usize]
    }
}
