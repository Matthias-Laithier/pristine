use super::CHECK as FUNCTION_CHECK;
use crate::checks::core::test_support::{Expected, assert_check, assert_findings, parse, python, rust};
use crate::syntax::Language;

fn python_function(statement_count: usize) -> String {
    let body: String = (0..statement_count - 1)
        .map(|index| format!("    total_{index} = {index}\n\n"))
        .collect();
    format!("def compute():\n{body}")
}

fn rust_function(non_blank_lines: usize) -> String {
    let body: String = (0..non_blank_lines - 2)
        .map(|index| format!("    let total_{index} = {index};\n\n"))
        .collect();
    format!("fn compute() {{\n{body}}}\n")
}

fn python_match_function() -> String {
    let cases: String = (0..24)
        .map(|index| format!("        case {index}:\n            return {index}\n"))
        .collect();
    format!("def label(value):\n    match value:\n{cases}        case _:\n            return 0\n")
}

fn function_cases() -> [(usize, Expected); 4] {
    [
        (30, &[]),
        (31, &[(1, "warning")]),
        (50, &[(1, "warning")]),
        (51, &[(1, "error")]),
    ]
}

#[test]
fn function_size_limits_ignore_blank_lines() {
    for (line_count, expected) in function_cases() {
        assert_check(&python(&python_function(line_count)), &FUNCTION_CHECK, expected);
        assert_check(&rust(&rust_function(line_count)), &FUNCTION_CHECK, expected);
    }
}

#[test]
fn typescript_methods_are_measured() {
    let body: String = (0..50)
        .map(|index| format!("    const total{index} = {index};\n"))
        .collect();
    let source = format!("class Invoice {{\n  total() {{\n{body}  }}\n}}\n");
    assert_check(
        &parse("invoice.ts", Language::TypeScript, &source),
        &FUNCTION_CHECK,
        &[(2, "error")],
    );
}

#[test]
fn exhaustive_single_clause_match_is_not_exempt() {
    assert_check(&python(&python_match_function()), &FUNCTION_CHECK, &[(1, "error")]);
}

#[test]
fn rust_impl_methods_and_test_functions_are_measured() {
    let method: String = rust_function(31).lines().map(|line| format!("    {line}\n")).collect();
    let findings = (FUNCTION_CHECK.run)(&rust(&format!("impl Invoice {{\n{method}}}\n")));
    assert_findings(&findings, FUNCTION_CHECK.check_id, &[(2, "warning")]);
    let message = &findings[0].message;
    assert!(message.contains("function 'compute'"), "{message}");
    assert_check(
        &rust(&format!("#[test]\n{}", rust_function(51))),
        &FUNCTION_CHECK,
        &[(2, "error")],
    );
}

#[test]
fn rust_closures_are_not_function_size_units() {
    let body: String = (0..50)
        .map(|index| format!("    let total_{index} = {index};\n"))
        .collect();
    let source = format!("static COMPUTE: fn() = || {{\n{body}}};\n");
    assert_check(&rust(&source), &FUNCTION_CHECK, &[]);
}
