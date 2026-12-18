use rustc_hash::FxHashMap;

use super::{RustImport, extract_rust_imports, read_rust_edges};
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::tests::{TempDir, rust_import};
use crate::syntax::{Language, parse_tree};

fn extracted(source: &str) -> Vec<RustImport> {
    let tree = parse_tree(Language::Rust, source.as_bytes()).expect("valid Rust");
    extract_rust_imports(source, &tree)
}

fn edges(files: Vec<SourceFile>) -> Vec<ImportEdge> {
    let imports: FxHashMap<String, Vec<RustImport>> = files
        .iter()
        .map(|file| (file.path.clone(), extracted(file.text())))
        .collect();
    read_rust_edges(&files, &imports)
}

#[test]
fn crate_use_stays_inside_nearest_manifest_crate() {
    let repo = TempDir::new("rust-workspace");
    repo.write("Cargo.toml", "[workspace]\nmembers = [\"crates/a\", \"crates/b\"]\n");
    repo.write("crates/a/Cargo.toml", "[package]\nname = \"a\"\n");
    repo.write("crates/b/Cargo.toml", "[package]\nname = \"b\"\n");
    let root = repo.path();
    let importer = format!("{root}/crates/a/src/importer.rs");
    let crate_root = format!("{root}/crates/a/src/lib.rs");
    let local = format!("{root}/crates/a/src/local.rs");
    let files = vec![
        SourceFile::new(&importer, "use crate::{local, stylist};\n"),
        SourceFile::new(&crate_root, "pub fn stylist() {}\n"),
        SourceFile::new(&local, ""),
        SourceFile::new(format!("{root}/crates/b/src/local.rs"), ""),
        SourceFile::new(format!("{root}/crates/b/src/stylist.rs"), ""),
    ];
    assert_eq!(
        edges(files),
        vec![
            ImportEdge::new(importer.as_str(), crate_root.as_str(), 1),
            ImportEdge::new(importer.as_str(), local.as_str(), 1),
        ]
    );
}

#[test]
fn extracts_cfg_wrapped_mod_declarations() {
    let source = concat!(
        "cfg_rt! {\n",
        "    pub mod runtime;\n",
        "    #[path = \"nested/custom.rs\"]\n",
        "    pub(crate) mod custom;\n",
        "    mod tests { mod nested; }\n",
        "    #[cfg(test)]\n",
        "    mod test_support;\n",
        "}\n",
        "cfg_if! {\n",
        "    if #[cfg(feature = \"rt\")] {\n",
        "        pub mod enabled;\n",
        "    } else {\n",
        "        mod fallback;\n",
        "    }\n",
        "}\n",
    );
    assert_eq!(
        extracted(source),
        vec![
            rust_import(2, "runtime", true, false),
            rust_import(4, "nested/custom.rs", true, false),
            rust_import(11, "enabled", true, false),
            rust_import(13, "fallback", true, false),
        ]
    );
}

#[test]
fn extracts_custom_macro_mod_declarations() {
    let source = concat!(
        "declare_mods! {\n",
        "    pub mod alpha;\n",
        "    #[path = \"sub/beta.rs\"]\n",
        "    mod beta;\n",
        "}\n",
    );
    assert_eq!(
        extracted(source),
        vec![
            rust_import(2, "alpha", true, false),
            rust_import(4, "sub/beta.rs", true, false),
        ]
    );
}

#[test]
fn ignores_generated_and_non_module_macro_tokens() {
    let source = concat!(
        "quote! { mod generated; }\n",
        "quote_spanned! { mod spanned; }\n",
        "declare_mods! {\n",
        "    quote! { mod nested; }\n",
        "    format!(\"mod formatted;\");\n",
        "    mod actual;\n",
        "}\n",
        "macro_rules! define { () => { mod defined; }; }\n",
        "fn scope() { declare_mods! { mod local; } }\n",
    );
    assert_eq!(extracted(source), vec![rust_import(6, "actual", true, false)]);
}

#[test]
fn resolves_cfg_wrapped_mod_edge() {
    let files = vec![
        SourceFile::new("tokio/src/lib.rs", "cfg_rt! { pub mod runtime; }\n"),
        SourceFile::new("tokio/src/runtime.rs", ""),
    ];
    assert_eq!(
        edges(files),
        vec![ImportEdge::new("tokio/src/lib.rs", "tokio/src/runtime.rs", 1)]
    );
}

#[test]
fn non_cfg_inner_attributes_mentioning_test_keep_production_mods() {
    let source = concat!(
        "#![cfg_attr(test, allow(clippy::float_cmp))]\n",
        "#![doc(test(no_crate_inject))]\n",
        "mod entry;\n",
    );
    assert_eq!(extracted(source), vec![rust_import(3, "entry", true, false)]);
}
