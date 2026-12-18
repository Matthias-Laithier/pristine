use super::run;
use crate::checks::testing::suite_b::test_support::{lines, parse};
use crate::syntax::Language;

#[test]
fn ignores_domain_expectations_but_flags_mock_receivers() {
    let domain_body = "    place.expect_type();\n".repeat(5);
    let domain =
        format!("#[test]\nfn domain() {{\n    let place = Place;\n    let label = \"Mock\";\n{domain_body}}}\n");
    assert!(run(&parse("tests/domain.rs", &domain, Language::Rust)).is_empty());
    let mock_body = "    file.expect_inner_read().returning(|| ());\n".repeat(4);
    let mock = format!("#[test]\nfn heavy() {{\n    let mut file = MockFile::default();\n{mock_body}}}\n");
    let findings = run(&parse("tests/heavy.rs", &mock, Language::Rust));
    assert_eq!(lines(&findings), [(2, "warning")]);
}

#[test]
fn counts_mockall_chain_evidence_without_other_mock_markers() {
    let body = "    file.expect_inner_read().return_const(());\n".repeat(4);
    let source = format!("#[test]\nfn chained() {{\n    let file = File;\n{body}}}\n");
    let findings = run(&parse("tests/chained.rs", &source, Language::Rust));
    assert_eq!(lines(&findings), [(2, "warning")]);
}
