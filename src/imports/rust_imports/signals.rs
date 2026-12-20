use std::sync::LazyLock;

use memchr::memmem;

use crate::syntax::splat::KindSet;
use crate::syntax::{Language, kind_id_for};

pub(super) struct ImportKinds {
    pub(super) inner_attr: u16,
    pub(super) attr: u16,
    pub(super) comments: KindSet,
    pub(super) mod_item: u16,
    pub(super) use_decl: u16,
    pub(super) macro_inv: u16,
    pub(super) module_containers: KindSet,
    pub(super) containers: KindSet,
}

fn kind_set(names: &str) -> KindSet {
    let list: Vec<&str> = names.split('|').collect();
    KindSet::from_kinds(&Language::Rust.ts_language(), &list)
}

pub(super) fn import_kinds() -> &'static ImportKinds {
    static KINDS: LazyLock<ImportKinds> = LazyLock::new(|| ImportKinds {
        inner_attr: kind_id_for(Language::Rust, "inner_attribute_item"),
        attr: kind_id_for(Language::Rust, "attribute_item"),
        comments: kind_set("line_comment|block_comment|doc_comment"),
        mod_item: kind_id_for(Language::Rust, "mod_item"),
        use_decl: kind_id_for(Language::Rust, "use_declaration"),
        macro_inv: kind_id_for(Language::Rust, "macro_invocation"),
        module_containers: kind_set("source_file|declaration_list"),
        containers: kind_set(
            "source_file|declaration_list|block|function_item|impl_item|trait_item|foreign_mod_item|expression_statement",
        ),
    });
    &KINDS
}

#[derive(Clone, Copy)]
pub(super) struct FileSignals {
    pub(super) has_use: bool,
    pub(super) has_mod: bool,
    pub(super) has_include: bool,
    pub(super) has_macro_mod: bool,
}

impl FileSignals {
    pub(super) fn from_bytes(bytes: &[u8]) -> Self {
        let has_bang = memchr::memchr(b'!', bytes).is_some();
        let has_mod = memmem::find(bytes, b"mod").is_some();
        Self {
            has_use: memmem::find(bytes, b"use").is_some(),
            has_mod,
            has_include: has_bang && memmem::find(bytes, b"include").is_some(),
            has_macro_mod: has_bang && has_mod && memchr::memchr(b';', bytes).is_some(),
        }
    }

    pub(super) fn slice_may_match(self, slice: &[u8]) -> bool {
        (self.has_use && memmem::find(slice, b"use").is_some())
            || (self.has_mod && memmem::find(slice, b"mod").is_some())
            || (self.has_include && memmem::find(slice, b"include").is_some())
    }
}
