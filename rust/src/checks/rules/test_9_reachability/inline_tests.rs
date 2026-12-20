use super::*;
use crate::checks::testing::suite_b::test_support::{graph, graph_paths, inline_rust_body, rust_body};

const INLINE_POSITIVE_SNIPPETS: &[&str] = &[
    "#[cfg(test)]\n#[path = \"../../tests/diff/mod.rs\"]\nmod tests;\n",
    "#[cfg(all(test, feature = \"extra\"))]\nmod gated {}\n",
    "#![cfg(test)]\npub fn only_in_tests() {}\n",
    "#[tokio::test]\nasync fn runs() {}\n",
    "#[test_case(1)]\nfn parameterized(_: i32) {}\n",
    "proptest! {\n    #[test]\n    fn prop() {}\n}\n",
    "quickcheck::quickcheck! {\n    fn prop(x: u8) -> bool { x == x }\n}\n",
    "pub const QUOTE: char = '\"';\n#[test]\nfn after_char_literal() {}\n",
    "#[cfg(test)]\npub const fn test_only_const_fn() -> usize { 1 }\n",
    "#[cfg(test)]\nuse std::fmt::Debug;\n#[test]\nfn real_test_after_cfg_use() {}\n",
];

const INLINE_NEGATIVE_SNIPPETS: &[&str] = &[
    "// #[cfg(test)]\n",
    "/* #[cfg(test)] mod fake {} */\n",
    "pub const DOC: &str = \"#[cfg(test)]\";\n",
    "pub const RAW: &str = r#\"#[test] fn fake() {}\"#;\n",
    "#[doc = \"#[cfg(test)]\"]\npub fn documented() {}\n",
    "#[cfg(not(test))]\npub fn prod_only() {}\n",
    "#[cfg(any(test, unix))]\npub fn shared() {}\n",
    "pub fn proptest() {}\npub fn cmp(proptest: u8) -> bool { proptest != 1 }\n",
    "#[derive(Arbitrary)]\n#[proptest(params = \"u8\")]\npub struct Config {\n    #[proptest(strategy = \"0..10u32\")]\n    pub port: u32,\n}\n",
    "macro_rules! gen_test { () => { #[test] fn generated() {} }; }\n",
    "pub fn expand() { let _ = quote! { #[test] fn generated() {} }; }\n",
    "pub fn parse() { let _ = syn::parse_quote! { #[test] fn generated() {} }; }\n",
    "pub fn expand_spanned() { let _ = quote::quote_spanned! { span => #[tokio::test] async fn generated() {} }; }\n",
    "#[cfg(test)]\nmod helpers;\n",
    "#[cfg(test)]\n#[path = \"helpers.rs\"]\npub(crate) mod helpers;\n",
    "#[cfg(test)]\nuse std::fmt::Debug;\n",
    "#[cfg(test)]\n#[allow(unused_imports)]\npub(crate) use std::fmt::Debug;\n",
    "#[cfg(test)]\npub const RUST_COVERAGE: Option<usize> = None;\n",
    "#[cfg(test)]\nstatic TEST_LIMIT: usize = 1;\n",
    "#[cfg(test)]\npub static mut TEST_FLAG: bool = false;\n",
    "#[cfg(test)]\ntype TestAlias = usize;\n",
];

fn flagged(files: &[(&str, &str)], edges: &[(&str, &str)]) -> Vec<String> {
    evaluate(&graph_paths(files), &graph(files, edges))
        .into_iter()
        .map(|finding| finding.path)
        .collect()
}

#[test]
fn recognizes_rust_cfg_test_attributes_and_test_macros_as_inline_roots() {
    let (helper, orphan) = (rust_body("helper"), rust_body("orphan"));
    for snippet in INLINE_POSITIVE_SNIPPETS {
        let source = format!("{}\n{snippet}", rust_body("inline"));
        let files = [
            ("src/inline.rs", source.as_str()),
            ("src/helper.rs", helper.as_str()),
            ("src/orphan.rs", orphan.as_str()),
        ];
        assert_eq!(
            flagged(&files, &[("src/inline.rs", "src/helper.rs")]),
            ["src/orphan.rs"],
            "{snippet}"
        );
    }
}

#[test]
fn ignores_comments_strings_non_test_cfgs_and_plain_identifiers_for_inline_roots() {
    let (root, orphan) = (inline_rust_body(), rust_body("orphan"));
    for snippet in INLINE_NEGATIVE_SNIPPETS {
        let decoy = format!("{}\n{snippet}", rust_body("decoy"));
        let files = [
            ("src/real_tests.rs", root.as_str()),
            ("src/decoy.rs", decoy.as_str()),
            ("src/orphan.rs", orphan.as_str()),
        ];
        assert_eq!(flagged(&files, &[]), ["src/decoy.rs", "src/orphan.rs"], "{snippet}");
    }
}
