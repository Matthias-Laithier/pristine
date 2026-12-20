use crate::checks::core::placement::common::test_support::{context, no_outcomes, owned_fixture};
use crate::reports::findings::Severity;

use super::check_module_cohesion_at;

const DISCONNECTED: &str = concat!(
    "pub fn alpha_one() -> u8 { 1 }\n",
    "pub fn alpha_two() -> u8 { alpha_one() }\n",
    "pub fn beta_one() -> u8 { 2 }\n",
    "pub fn beta_two() -> u8 { beta_one() }\n",
    "pub fn gamma_one() -> u8 { 3 }\n",
    "pub fn gamma_two() -> u8 { gamma_one() }\n",
);
const COHESIVE: &str = concat!(
    "pub struct Token { value: u8 }\n",
    "pub fn make_token() -> Token { Token { value: 1 } }\n",
    "pub fn token_name() -> Token { helper() }\n",
    "pub fn token_value() -> u8 { 1 }\n",
    "impl Token { pub fn value(&self) -> u8 { token_value() } }\n",
    "fn helper() -> Token { Token { value: 2 } }\n",
);
const DIRECTORIES: &[&str] = &["src/alpha", "src/beta", "src/gamma"];
const SINGLETONS: &str = concat!(
    "pub fn alpha_one() -> u8 { 1 }\n",
    "pub fn beta_one() -> u8 { 2 }\n",
    "pub fn gamma_one() -> u8 { 3 }\n",
    "pub fn delta_one() -> u8 { 4 }\n",
);

fn consumer(symbol: &str) -> String {
    format!("use crate::shared::mixed::{symbol};\npub const VALUE: u8 = 1;\n")
}

fn files_at(source: &str, symbols: &[&str], directories: &[&str]) -> Vec<(String, String)> {
    let mut files = vec![("src/shared/mixed.rs".to_string(), source.to_string())];
    files.extend(
        directories
            .iter()
            .zip(symbols)
            .map(|(directory, symbol)| (format!("{directory}/use.rs"), consumer(symbol))),
    );
    files
}

fn files(source: &str, symbols: &[&str]) -> Vec<(String, String)> {
    files_at(source, symbols, DIRECTORIES)
}

#[test]
fn flags_three_disjoint_rust_consumer_directories() {
    let symbols = ["alpha_two", "beta_two", "gamma_two"];
    let (repo, paths) = owned_fixture("cohesion-rust-three", &files(DISCONNECTED, &symbols));
    let outcomes = no_outcomes();
    let findings = check_module_cohesion_at(&context(&paths, &outcomes), repo.root());
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].path, "src/shared/mixed.rs");
    assert_eq!(findings[0].severity, Severity::Error);
    assert_eq!(
        findings[0].message,
        "module 'src/shared/mixed.rs' holds 3 unrelated symbol groups used by disjoint directories; split into focused modules"
    );
}

#[test]
fn cohesive_rust_module_is_clean_with_disjoint_consumers() {
    let symbols = ["Token", "make_token", "token_name"];
    let (repo, paths) = owned_fixture("cohesion-rust-cohesive", &files(COHESIVE, &symbols));
    let outcomes = no_outcomes();
    assert!(check_module_cohesion_at(&context(&paths, &outcomes), repo.root()).is_empty());
}

#[test]
fn singleton_utility_exports_do_not_form_multi_symbol_groups() {
    let symbols = ["alpha_one", "beta_one"];
    let (repo, paths) = owned_fixture("cohesion-rust-utilities", &files(SINGLETONS, &symbols));
    let outcomes = no_outcomes();
    assert!(check_module_cohesion_at(&context(&paths, &outcomes), repo.root()).is_empty());
}

#[test]
fn local_module_tree_consumers_are_not_disjoint_features() {
    let symbols = ["alpha_two", "beta_two", "gamma_two"];
    let directories = ["src/shared", "src", "src/shared/alpha"];
    let files = files_at(DISCONNECTED, &symbols, &directories);
    let (repo, paths) = owned_fixture("cohesion-rust-local", &files);
    let outcomes = no_outcomes();
    assert!(check_module_cohesion_at(&context(&paths, &outcomes), repo.root()).is_empty());
}

#[test]
fn pure_rust_barrel_reexport_does_not_mask_disjoint_consumers() {
    let symbols = ["alpha_two", "beta_two", "gamma_two"];
    let mut files = files(DISCONNECTED, &symbols);
    files.push((
        "src/facade/reexport.rs".to_string(),
        "pub use crate::shared::mixed::{alpha_two, beta_two, gamma_two};\n".to_string(),
    ));
    let (repo, paths) = owned_fixture("cohesion-rust-barrel", &files);
    let outcomes = no_outcomes();
    let findings = check_module_cohesion_at(&context(&paths, &outcomes), repo.root());
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].path, "src/shared/mixed.rs");
    assert_eq!(findings[0].severity, Severity::Error);
}
