use tree_sitter::Node;

use super::parse;
use crate::syntax::rust_test_scope::is_in_rust_test_scope_fallback;
use crate::syntax::splat::advance;
use crate::syntax::{Language, ParsedFile, is_in_rust_test_scope};

const PARITY_FIXTURES: &[&str] = &[
    concat!(
        "#[cfg(test)]\n",
        "// test note\n",
        "#[allow(unsafe_code)]\n",
        "#[cached]\n",
        "fn cfg_helper() { unsafe { do_it(); } }\n",
        "#[allow(unsafe_code)]\n",
        "fn prod_fn() {}\n",
    ),
    concat!(
        "#[test]\n",
        "// note between test attr and allow\n",
        "#[allow(unsafe_code)]\n",
        "#[cached]\n",
        "fn test_case() { assert!(true); }\n",
        "#[proptest]\n",
        "#[allow(dead_code)]\n",
        "struct NotAFunction { x: u32 }\n",
    ),
    concat!(
        "#[cfg(all(unix, test))]\n",
        "/* block */\n",
        "#[allow(unsafe_code)]\n",
        "mod gated {\n",
        "    fn inner() {}\n",
        "}\n",
        "#[cfg(any(test, feature = \"test-utils\"))]\n",
        "#[allow(unsafe_code)]\n",
        "fn prod_reachable() {}\n",
        "#[cfg(not(test))]\n",
        "#[allow(unsafe_code)]\n",
        "fn prod_only() {}\n",
    ),
    concat!(
        "mod inner_cfg {\n",
        "    #![cfg(test)]\n",
        "    #[allow(unsafe_code)]\n",
        "    fn helper() {}\n",
        "}\n",
        "fn with_block() {\n",
        "    {\n",
        "        #![cfg(test)]\n",
        "        let x = 1;\n",
        "    }\n",
        "    #[cfg(test)]\n",
        "    #[allow(unused)]\n",
        "    let y = 2;\n",
        "    let z = 3;\n",
        "}\n",
    ),
    concat!(
        "proptest! { #[test] fn prop(x in 0..10u32) { assert!(x < 10); } }\n",
        "quickcheck! { fn qc(x: u8) -> bool { x == x } }\n",
        "#[cfg(test)]\n",
        "#[cfg(test)]\n",
        "fn double_cfg() {}\n",
    ),
];

fn all_nodes<'a>(parsed: &'a ParsedFile) -> Vec<Node<'a>> {
    let mut out = Vec::new();
    let mut cursor = parsed.tree.walk();
    loop {
        out.push(cursor.node());
        if !advance(&mut cursor) {
            return out;
        }
    }
}

fn assert_full_ast_parity(source: &str) {
    let parsed = parse(Language::Rust, source);
    assert!(parsed.total_named() > 0, "fixture must use indexed path");
    for node in all_nodes(&parsed) {
        let indexed = is_in_rust_test_scope(&parsed, node);
        let fallback = is_in_rust_test_scope_fallback(&parsed, node);
        assert_eq!(
            indexed,
            fallback,
            "scope mismatch on {} ({:?}) in:\n{}",
            node.kind(),
            parsed.node_text(node),
            source,
        );
    }
}

#[test]
fn indexed_test_scope_matches_fallback_across_all_ast_nodes() {
    for source in PARITY_FIXTURES {
        assert_full_ast_parity(source);
    }
}

#[test]
fn cfg_test_marks_intervening_attributes_and_comments_as_test_scope() {
    let source = concat!(
        "#[cfg(test)]\n",
        "// test-only note\n",
        "#[allow(unsafe_code)]\n",
        "#[cached]\n",
        "fn helper() {}\n",
    );
    let parsed = parse(Language::Rust, source);
    let attrs = parsed.nodes_of(&["attribute_item"]);
    assert_eq!(attrs.len(), 3);
    assert!(!is_in_rust_test_scope(&parsed, attrs[0]));
    assert!(is_in_rust_test_scope(&parsed, attrs[1]));
    assert!(is_in_rust_test_scope(&parsed, attrs[2]));
    let comments = parsed.nodes_of(&["line_comment"]);
    assert_eq!(comments.len(), 1);
    assert!(is_in_rust_test_scope(&parsed, comments[0]));
}

#[test]
fn non_cfg_test_attr_does_not_mark_intervening_attributes_or_comments() {
    let source = concat!(
        "#[test]\n",
        "// note\n",
        "#[allow(unsafe_code)]\n",
        "#[cached]\n",
        "fn case() {}\n",
    );
    let parsed = parse(Language::Rust, source);
    let attrs = parsed.nodes_of(&["attribute_item"]);
    assert_eq!(attrs.len(), 3);
    assert!(!is_in_rust_test_scope(&parsed, attrs[0]));
    assert!(!is_in_rust_test_scope(&parsed, attrs[1]));
    assert!(!is_in_rust_test_scope(&parsed, attrs[2]));
    let comments = parsed.nodes_of(&["line_comment"]);
    assert_eq!(comments.len(), 1);
    assert!(!is_in_rust_test_scope(&parsed, comments[0]));
    let funcs = parsed.nodes_of(&["function_item"]);
    assert_eq!(funcs.len(), 1);
    assert!(is_in_rust_test_scope(&parsed, funcs[0]));
}
