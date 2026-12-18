use super::super::input::{extract_cohesion_facts, extract_cohesion_facts_with_tree};
use super::pure_barrel;
use crate::checks::core::placement::common::test_support::parse;
use crate::reports::outcomes::CohesionFacts;
use crate::syntax::Language;

pub(super) const DISCONNECTED: &str = concat!(
    "pub fn alpha_one() -> u8 { 1 }\n",
    "pub fn alpha_two() -> u8 { alpha_one() }\n",
    "pub fn beta_one() -> u8 { 2 }\n",
    "pub fn beta_two() -> u8 { beta_one() }\n",
    "pub fn gamma_one() -> u8 { 3 }\n",
    "pub fn gamma_two() -> u8 { gamma_one() }\n",
);
pub(super) const COHESIVE: &str = concat!(
    "pub struct Token { value: u8 }\n",
    "pub fn make_token() -> Token { Token { value: 1 } }\n",
    "pub fn token_name() -> Token { helper() }\n",
    "pub fn token_value() -> u8 { 1 }\n",
    "impl Token { pub fn value(&self) -> u8 { token_value() } }\n",
    "fn helper() -> Token { Token { value: 2 } }\n",
);
const CHECK_SOURCE: &str = concat!(
    "pub const CHECK: u8 = 1;\n",
    "pub fn run() -> u8 { CHECK + helper() }\n",
    "pub fn helper() -> u8 { 1 }\n",
    "pub fn run_twice() -> u8 { run() + run() }\n",
    "pub fn beta_one() -> u8 { 2 }\n",
    "pub fn beta_two() -> u8 { beta_one() }\n",
);
const CFG_TEST: &str = concat!(
    "pub fn alpha_one() -> u8 { 1 }\n",
    "pub fn alpha_two() -> u8 { alpha_one() }\n",
    "#[cfg(test)]\npub fn beta_one() -> u8 { 2 }\n",
    "#[cfg(test)]\npub fn beta_two() -> u8 { beta_one() }\n",
    "#[cfg(test)]\npub fn gamma_one() -> u8 { 3 }\n",
    "#[cfg(test)]\npub fn gamma_two() -> u8 { gamma_one() }\n",
);

fn extracted(path: &str, source: &str) -> CohesionFacts {
    extract_cohesion_facts(path, source).expect("Rust cohesion facts")
}

#[test]
fn encodes_three_disconnected_public_clusters() {
    let expected = "alpha_one,alpha_two|beta_one,beta_two|gamma_one,gamma_two";
    assert_eq!(extracted("src/shared/mixed.rs", DISCONNECTED).0, expected);
}

#[test]
fn struct_impl_and_private_helpers_form_one_component() {
    assert_eq!(extracted("src/shared/token.rs", COHESIVE).0, "");
}

#[test]
fn public_check_constant_links_with_run_and_helpers() {
    let expected = "CHECK,helper,run,run_twice|beta_one,beta_two";
    assert_eq!(extracted("src/shared/check.rs", CHECK_SOURCE).0, expected);
}

#[test]
fn exempt_filenames_and_test_paths_return_no_facts() {
    let paths = [
        "src/mod.rs",
        "src/lib.rs",
        "src/main.rs",
        "src/consts.rs",
        "src/constants.rs",
        "src/types.rs",
        "src/models.rs",
        "src/paths.rs",
        "tests/mixed.rs",
        "src/mixed_tests.rs",
    ];
    for path in paths {
        assert_eq!(extract_cohesion_facts(path, DISCONNECTED), None, "{path}");
    }
}

#[test]
fn value_only_and_pure_reexport_files_are_exempt() {
    let values = "pub const A: u8 = 1;\npub static B: u8 = 2;\npub type C = u8;\npub type D = C;\n";
    assert_eq!(extracted("src/values.rs", values).0, "");
    let barrel = concat!(
        "pub use crate::alpha::{alpha_one, alpha_two};\n",
        "pub use crate::beta::{beta_one, beta_two};\n",
    );
    assert_eq!(extracted("src/api.rs", barrel).0, "");
    assert!(pure_barrel(barrel));
}

#[test]
fn cfg_test_items_and_inner_test_files_are_ignored() {
    assert_eq!(extracted("src/mixed.rs", CFG_TEST).0, "");
    let inner = format!("#![cfg(test)]\n{DISCONNECTED}");
    assert_eq!(extracted("src/mixed.rs", &inner).0, "");
}

#[test]
fn tree_and_disk_extraction_match_and_encode_rust_imports() {
    let source = format!("use crate::shared::mixed::{{alpha_two, beta_two}};\n{DISCONNECTED}");
    let legacy = extract_cohesion_facts("src/shared/mixed.rs", &source);
    let parsed = parse("src/shared/mixed.rs", &source, Language::Rust);
    assert_eq!(
        extract_cohesion_facts_with_tree("src/shared/mixed.rs", &source, &parsed.tree),
        legacy
    );
    assert_eq!(legacy.expect("facts").1, "\n1:alpha_two,beta_two\n");
}

#[test]
fn small_utility_modules_stay_below_the_public_threshold() {
    let source = "pub fn a() -> u8 { 1 }\npub fn b() -> u8 { 2 }\npub fn c() -> u8 { 3 }\n";
    assert_eq!(extracted("src/common.rs", source).0, "");
}
