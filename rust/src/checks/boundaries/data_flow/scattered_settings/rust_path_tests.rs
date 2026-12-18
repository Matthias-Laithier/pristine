use super::check_scattered_settings;
use crate::checks::boundaries::data_flow::common::test_support::{finding_lines, parse_rust};

fn lines(path: &str, source: &str) -> Vec<usize> {
    let parsed = parse_rust(path, source);
    finding_lines(&parsed, check_scattered_settings)
}

#[test]
fn rust_build_scripts_benches_and_examples_are_exempt() {
    let target = "fn main() {\n    std::env::var(\"TARGET\");\n}\n";
    assert!(lines("crates/ruff/build.rs", target).is_empty());
    assert!(lines("benches/demo.rs", target).is_empty());
    assert!(lines("examples/demo/src/main.rs", target).is_empty());
    let api_key = "fn client() {\n    std::env::var(\"API_KEY\");\n}\n";
    assert_eq!(lines("src/client.rs", api_key), vec![2]);
}
