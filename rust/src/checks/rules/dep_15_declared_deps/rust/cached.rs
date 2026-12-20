use std::path::Path;
use std::sync::LazyLock;

use memchr::memmem;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::CargoDeps;
use super::macro_modules::{self, advance_cursor, is_skipped_kind};
use crate::imports::rust_imports::RustImport;
use crate::reports::outcomes::{Outcome, RustDepFacts};
use crate::syntax::splat::KindSet;
use crate::syntax::{Language, ParsedFile, kind_id_for, node_text};

const INTERNAL: &[&str] = &["crate", "self", "super", "std", "core", "alloc", "proc_macro", "test"];
type DepKinds = ([u16; 5], KindSet, KindSet, KindSet);

fn dep_kinds() -> &'static DepKinds {
    static KINDS: LazyLock<DepKinds> = LazyLock::new(|| {
        let lang = Language::Rust.ts_language();
        let set = |s: &str| KindSet::from_kinds(&lang, &s.split('|').collect::<Vec<_>>());
        let skipped = "attribute_item|inner_attribute_item|line_comment|block_comment|doc_comment|string_literal|raw_string_literal";
        debug_assert!(skipped.split('|').all(is_skipped_kind));
        let ids = [
            "macro_invocation",
            "macro_definition",
            "use_declaration",
            "use_wildcard",
            "use_as_clause",
        ]
        .map(|n| kind_id_for(Language::Rust, n));
        let named =
            set("function_item|struct_item|enum_item|trait_item|type_item|const_item|static_item|union_item|mod_item");
        (ids, named, set("impl_item|foreign_mod_item"), set(skipped))
    });
    &KINDS
}

fn runtime_external_crates(imports: &[RustImport]) -> impl Iterator<Item = &str> {
    imports
        .iter()
        .filter(|i| !i.in_test && !i.is_mod_decl)
        .filter_map(|i| i.path.split("::").next())
        .filter(|s| !INTERNAL.contains(s))
}

pub(super) fn runtime_imported_names(imports: &[RustImport]) -> FxHashSet<&str> {
    imports
        .iter()
        .filter(|i| !i.in_test && !i.is_mod_decl)
        .filter_map(|i| {
            let path = i.path.strip_suffix("::self").unwrap_or(&i.path);
            path.rsplit_once("::").map(|(_, leaf)| leaf)
        })
        .collect()
}

fn insert_allowed<'a>(exts: Option<&FxHashSet<&str>>, shadowed: &mut FxHashSet<&'a str>, name: &'a str) {
    if exts.is_none_or(|allowed| allowed.contains(name)) {
        shadowed.insert(name);
    }
}

struct DepFactCollector<'a, 'b> {
    text: &'a str,
    externals: Option<&'b FxHashSet<&'b str>>,
    want: [bool; 3],
    has_glob: bool,
    shadowed: FxHashSet<&'a str>,
}

impl<'a, 'b> DepFactCollector<'a, 'b> {
    fn record_field(&mut self, node: Node<'_>, field: &str) {
        if let Some(child) = node.child_by_field_name(field) {
            let name = node_text(self.text, child).trim_start_matches("r#");
            insert_allowed(self.externals, &mut self.shadowed, name);
        }
    }

    fn scan_macro(&mut self, node: Node<'_>) {
        if self.want[2] {
            let (exts, shadowed) = (self.externals, &mut self.shadowed);
            macro_modules::scan_macro(node, self.text, &mut |name| insert_allowed(exts, shadowed, name));
        }
    }

    fn subtree_can_match(&self, node: Node<'_>) -> bool {
        let Some(exts) = self.externals else { return true };
        let slice = &self.text.as_bytes()[node.start_byte()..node.end_byte()];
        let glob = self.want[0]
            && !self.has_glob
            && memchr::memchr(b'*', slice).is_some()
            && memmem::find(slice, b"use").is_some();
        glob || exts
            .iter()
            .any(|n| !self.shadowed.contains(*n) && memmem::find(slice, n.as_bytes()).is_some())
    }

    fn use_matches(&self, node: Node<'_>) -> bool {
        let s = &self.text.as_bytes()[node.start_byte()..node.end_byte()];
        (self.want[0] && !self.has_glob && memchr::memchr(b'*', s).is_some())
            || (self.want[1] && memmem::find(s, b"as").is_some())
    }

    fn visit(&mut self, node: Node<'_>) -> bool {
        if node.child_count() == 0 {
            return false;
        }
        let id = node.kind_id();
        let ([macro_inv, macro_def, use_decl, use_wild, use_as], named, containers, skipped) = dep_kinds();
        match id {
            _ if id == *macro_inv => {
                self.scan_macro(node);
                false
            }
            _ if skipped.contains(id) => false,
            _ if id == *macro_def || id == *use_as => {
                self.record_field(node, if id == *macro_def { "name" } else { "alias" });
                false
            }
            _ if id == *use_decl => self.use_matches(node),
            _ if id == *use_wild => {
                self.has_glob = self.has_glob || node.named_child(0).is_some();
                false
            }
            _ if named.contains(id) => {
                self.record_field(node, "name");
                self.subtree_can_match(node)
            }
            _ => !containers.contains(id) || self.subtree_can_match(node),
        }
    }
}

pub(super) fn collect_scoped_names<'a>(
    tree: &tree_sitter::Tree,
    text: &'a str,
    externals: Option<&FxHashSet<&str>>,
) -> (bool, FxHashSet<&'a str>) {
    let bytes = text.as_bytes();
    let has_use = memmem::find(bytes, b"use").is_some();
    let mut c = DepFactCollector {
        text,
        externals,
        want: [
            has_use && memchr::memchr(b'*', bytes).is_some(),
            has_use && memmem::find(bytes, b"as").is_some(),
            memchr::memchr(b'!', bytes).is_some() && memmem::find(bytes, b"mod").is_some(),
        ],
        has_glob: false,
        shadowed: FxHashSet::default(),
    };
    let mut cursor = tree.root_node().walk();
    while !((!c.want[0] || c.has_glob) && c.externals.is_some_and(|e| c.shadowed.len() == e.len())) {
        if !(c.visit(cursor.node()) && cursor.goto_first_child()) && !advance_cursor(&mut cursor) {
            break;
        }
    }
    (c.has_glob, c.shadowed)
}

pub(crate) fn extract_rust_dep_facts(parsed: &ParsedFile, imports: &[RustImport]) -> RustDepFacts {
    let externals: FxHashSet<&str> = runtime_external_crates(imports).collect();
    if externals.is_empty() {
        return (false, Vec::new());
    }
    let (has_glob, shadowed) = collect_scoped_names(&parsed.tree, &parsed.text, Some(&externals));
    let mut list: Vec<String> = shadowed.into_iter().map(str::to_string).collect();
    list.sort_unstable();
    (has_glob, list)
}

pub(super) fn sibling_module(directory: &str, name: &str) -> bool {
    let dir = Path::new(directory);
    dir.join(format!("{name}.rs")).is_file() || dir.join(name).is_dir()
}

pub(super) fn needs_deps(path: &str, outcomes: &FxHashMap<String, Outcome>) -> bool {
    !matches!(
        outcomes.get(path),
        Some(Outcome::Checked(c)) if runtime_external_crates(&c.rust_imports).next().is_none()
    )
}

pub(super) fn cached_clear(imports: &[RustImport], deps: &CargoDeps, directory: &str) -> bool {
    let mut imported: Option<FxHashSet<&str>> = None;
    for name in runtime_external_crates(imports) {
        if deps.own_crates.contains(name) || deps.is_direct_runtime(name) {
            continue;
        }
        let leaves = imported.get_or_insert_with(|| runtime_imported_names(imports));
        if !leaves.contains(name) && !sibling_module(directory, name) && deps.finding_for(name).is_some() {
            return false;
        }
    }
    true
}
