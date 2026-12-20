use super::CHECK as EMPTY_BODIES_CHECK;
use crate::reports::findings::Severity;
use crate::syntax::{Language, ParsedFile};

fn run_rust(path: &str, source: &str, is_test: bool) -> Vec<(usize, Severity)> {
    let parsed = ParsedFile::parse(path.to_string(), Language::Rust, source.to_string(), is_test).unwrap();
    (EMPTY_BODIES_CHECK.run)(&parsed)
        .into_iter()
        .map(|finding| (finding.line, finding.severity))
        .collect()
}

#[test]
fn flags_empty_rust_production_functions_and_inherent_methods() {
    let source = concat!(
        "fn save_order() {}\n",
        "pub async fn sync_state() {\n    // TODO: wire up\n}\n",
        "struct Store;\n",
        "impl Store {\n",
        "    pub fn flush(&self) {}\n",
        "    pub fn active(&self) -> bool { true }\n",
        "}\n",
        "#[cfg(not(test))]\n",
        "fn prod_only() {}\n",
    );
    assert_eq!(
        run_rust("src/store.rs", source, false),
        vec![
            (1, Severity::Error),
            (2, Severity::Error),
            (7, Severity::Error),
            (11, Severity::Error),
        ]
    );
}

#[test]
fn protects_traits_trait_impls_and_intentional_noops() {
    let protected = concat!(
        "trait Hook {\n    fn on_start(&self) {}\n    fn required(&self);\n}\n",
        "struct Runner;\n",
        "impl Hook for Runner {\n    fn on_start(&self) {}\n    fn required(&self) {}\n}\n",
        "fn noop() {}\n",
        "fn noop_handler() {}\n",
        "fn default_no_op() {}\n",
        "fn do_nothing() {}\n",
        "fn silent_hook() {\n    /* intentional no-op */\n}\n",
    );
    assert!(run_rust("src/runner.rs", protected, false).is_empty());
}

#[test]
fn protects_cfg_shims_test_scopes_and_non_production_targets() {
    let protected = concat!(
        "#[cfg(not(feature = \"metrics\"))]\n",
        "pub fn record_metric(_name: &str) {}\n",
        "#[cfg(unix)]\n",
        "mod platform {\n    pub fn init_console() {}\n}\n",
        "mod inner_cfg {\n    #![cfg(windows)]\n    pub fn setup() {}\n}\n",
        "struct Recorder;\n",
        "#[cfg(not(feature = \"metrics\"))]\n",
        "impl Recorder {\n    pub fn flush(&self) {}\n}\n",
        "/// Intentional no-op on this backend.\n",
        "pub fn sync_cache() {}\n",
        "#[doc = \"No-op when tracing is disabled.\"]\n",
        "pub fn emit_trace() {}\n",
        "#[cfg(test)]\n",
        "mod tests {\n    fn helper() {}\n    #[test]\n    fn empty_test() {}\n}\n",
        "#[test]\n",
        "fn standalone_test() {}\n",
    );
    assert!(run_rust("src/runner.rs", protected, false).is_empty());
    assert!(run_rust("src/unix_only.rs", "#![cfg(unix)]\npub fn init() {}\n", false).is_empty());
    assert!(run_rust("tests/runner.rs", "fn helper() {}\n", true).is_empty());
    assert!(run_rust("examples/demo.rs", "fn main() {}\n", false).is_empty());
    assert!(run_rust("benches/perf.rs", "fn bench() {}\n", false).is_empty());
    assert!(run_rust("build.rs", "fn main() {}\n", false).is_empty());
}
