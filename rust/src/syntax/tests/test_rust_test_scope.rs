use super::parse;
use crate::syntax::{Language, is_in_rust_test_scope, is_rust_cfg_test_attribute, is_rust_test_attribute};

const CFG_TEST_ONLY: &[&str] = &[
    "#[cfg(test)]",
    "#![cfg(test)]",
    "#[core::cfg(test)]",
    "#[::std::cfg(all(unix, test))]",
    "#[cfg(all(unix, test))]",
    "#[cfg(all(test, feature = \"slow\"))]",
    "#[cfg(all(unix, test,))]",
    "#[cfg(any(test))]",
    "#[cfg(any(all(unix, test), all(windows, test)))]",
    "#[cfg(not(not(test)))]",
    "#[cfg(not(any(not(test), unix)))]",
    "#[cfg(all(unix, not(not(test))))]",
    "#[cfg(all(test, true))]",
    "#[cfg(any(test, false))]",
    "#[cfg(r#test)]",
];

const CFG_NOT_TEST_ONLY: &[&str] = &[
    "#[cfg(any(test, feature = \"test-utils\"))]",
    "#[cfg(any(test, unix))]",
    "#[cfg(any(feature = \"extra\", test))]",
    "#[cfg(not(test))]",
    "#[cfg(not(not(not(test))))]",
    "#[cfg(all(unix, not(test)))]",
    "#[cfg(any(test, true))]",
    "#[cfg(any())]",
    "#[cfg(all())]",
    "#[cfg(all(test, not(test)))]",
    "#[cfg(feature = \"test\")]",
    "#[cfg(feature = \"testing\")]",
    "#[cfg(feature = \"test-utils\")]",
    "#[cfg(feature = r#\"test\"#)]",
    "#[cfg(all(unix, feature = \"test\"))]",
    "#[cfg(test = \"yes\")]",
    "#[cfg_attr(test, derive(Debug))]",
    "#[cfg_attr(test, allow(dead_code))]",
];

const TEST_MACROS: &[&str] = &[
    "#[test]",
    "#[r#test]",
    "#[tokio::test]",
    "#[tokio::test(flavor = \"multi_thread\", worker_threads = 2)]",
    "#[async_std::test]",
    "#[actix_rt::test]",
    "#[sqlx::test(fixtures(\"users\"))]",
    "#[test_log::test(tokio::test)]",
    "#[core::prelude::v1::test]",
    "#[rstest]",
    "#[rstest::rstest]",
    "#[test_case(1, 2)]",
    "#[test_matrix([1, 2])]",
    "#[wasm_bindgen_test]",
    "#[wasm_bindgen_test::wasm_bindgen_test]",
    "#[proptest]",
    "#[quickcheck]",
    "#[traced_test]",
    "#[rocket::async_test]",
];

const NON_TEST_ATTRIBUTES: &[&str] = &[
    "#![test]",
    "#[doc(test(no_crate_inject))]",
    "#[doc = \"test\"]",
    "#[path = \"test.rs\"]",
    "#[allow(test)]",
    "#[serde(rename = \"test\")]",
    "#[test = \"value\"]",
];

const AST_SCOPE_FIXTURE: &str = concat!(
    "#[cfg(all(unix, test))]\n// comment\n/* block */\n#[allow(dead_code)]\n",
    "mod unix_tests { fn in_unix_test() {} }\n",
    "#[cfg(any(test, feature = \"test-utils\"))]\nmod shared { fn reachable_in_prod() {} }\n",
    "mod inner_attr_mod { #![cfg(test)] fn in_inner_cfg_test() {} }\n",
    "fn production_fn() {}\n",
);

#[test]
fn cfg_predicate_logic_distinguishes_test_only_from_production_reachable() {
    for attr in CFG_TEST_ONLY {
        assert!(is_rust_cfg_test_attribute(attr), "expected cfg-test: {attr}");
        assert!(is_rust_test_attribute(attr), "expected test attr: {attr}");
    }
    for attr in CFG_NOT_TEST_ONLY {
        assert!(!is_rust_cfg_test_attribute(attr), "expected non-cfg-test: {attr}");
        assert!(!is_rust_test_attribute(attr), "expected non-test attr: {attr}");
    }
}

#[test]
fn handles_comments_inside_attributes() {
    for attr in [
        "#[cfg(/* not( */ test /* ) */)]",
        "#[cfg(all(test, // comment\n unix))]",
        "#[cfg(/* outer /* not(test) */ */ test)]",
        "#[/* comment */ test]",
        "#[tokio::/* comment */test(flavor = \"multi_thread\")]",
    ] {
        assert!(is_rust_test_attribute(attr), "expected test attr: {attr}");
    }
    for attr in [
        "#[cfg(not(/* test */ unix))]",
        "#[cfg(/* test */ unix)]",
        "#[cfg(any(test, /* comment */ feature = \"test-utils\"))]",
    ] {
        assert!(!is_rust_test_attribute(attr), "expected non-test attr: {attr}");
    }
}

#[test]
fn recognizes_test_attribute_macros_and_rejects_non_test_attributes() {
    for attr in TEST_MACROS {
        assert!(is_rust_test_attribute(attr), "expected test attr: {attr}");
        assert!(!is_rust_cfg_test_attribute(attr), "not a cfg attr: {attr}");
    }
    for attr in NON_TEST_ATTRIBUTES {
        assert!(!is_rust_test_attribute(attr), "expected non-test attr: {attr}");
    }
}

#[test]
fn ast_scope_handles_comments_inner_attrs_and_cfg_variants() {
    let parsed = parse(Language::Rust, AST_SCOPE_FIXTURE);
    let funcs: Vec<_> = parsed
        .nodes_of(&["function_item"])
        .into_iter()
        .map(|node| {
            let name = parsed.text_of(node.child_by_field_name("name")).unwrap_or("");
            (name, is_in_rust_test_scope(&parsed, node))
        })
        .collect();
    assert_eq!(
        funcs,
        vec![
            ("in_unix_test", true),
            ("reachable_in_prod", false),
            ("in_inner_cfg_test", true),
            ("production_fn", false),
        ]
    );
}

#[test]
fn file_level_inner_cfg_test_marks_entire_file() {
    let parsed = parse(Language::Rust, "#![cfg(all(unix, test))]\nfn helper() {}\n");
    let func = parsed.nodes_of(&["function_item"])[0];
    assert!(is_in_rust_test_scope(&parsed, func));
}

#[test]
fn outer_cfg_test_on_statement_does_not_leak_to_sibling_statement() {
    let source = "fn prod() {\n    #[cfg(test)]\n    let a = only_test();\n    let b = always_prod();\n}\n";
    let parsed = parse(Language::Rust, source);
    let calls = parsed.nodes_of(&["call_expression"]);
    assert_eq!(calls.len(), 2);
    assert!(is_in_rust_test_scope(&parsed, calls[0]));
    assert!(!is_in_rust_test_scope(&parsed, calls[1]));
}

#[test]
fn fn_only_attrs_on_production_types_and_fields_do_not_exempt_items() {
    let source = concat!(
        "#[derive(Arbitrary)]\n#[proptest(params = \"u8\")]\nstruct Config {\n",
        "    #[proptest(strategy = \"0..10u32\")]\n    port: u32,\n}\n",
        "#[proptest]\nfn prop(x: u32) { assert!(x < 10); }\n",
    );
    let parsed = parse(Language::Rust, source);
    let structs = parsed.nodes_of(&["struct_item"]);
    let fields = parsed.nodes_of(&["field_declaration"]);
    let funcs = parsed.nodes_of(&["function_item"]);
    assert!(!is_in_rust_test_scope(&parsed, structs[0]));
    assert!(!is_in_rust_test_scope(&parsed, fields[0]));
    assert!(is_in_rust_test_scope(&parsed, funcs[0]));
}

#[test]
fn function_like_test_macros_mark_inner_nodes_as_test_scope() {
    let source = concat!(
        "proptest! { #[test] fn prop(x in 0..10u32) { assert!(x < 10); } }\n",
        "quickcheck::quickcheck! { fn qc(x: u8) -> bool { x == x } }\n",
        "fn prod() { println!(\"hi\"); }\n",
    );
    let parsed = parse(Language::Rust, source);
    let macros = parsed.nodes_of(&["macro_invocation"]);
    assert_eq!(macros.len(), 3);
    assert!(is_in_rust_test_scope(&parsed, macros[0]));
    assert!(is_in_rust_test_scope(&parsed, macros[1]));
    assert!(!is_in_rust_test_scope(&parsed, macros[2]));
}
