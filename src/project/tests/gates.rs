use super::*;
use crate::project::tests_support::{TempProject, summaries as messages};

fn expected(message: &str, line: usize) -> (Severity, String, usize) {
    (Severity::Error, message.to_string(), line)
}
#[test]
fn check_all_must_run_check() {
    let project = TempProject::with_makefile(
        "dev:\n\t./run\ncheck:\n\tpytest\n\tpristine check .\n\ncheck-all: slow\n\tpytest -m slow\nslow:\n\t$(MAKE) -C web check\n",
    );
    assert_eq!(
        messages(&project, check_gates),
        vec![expected(
            "'check-all' does not run 'check'; list it as a prerequisite ('check-all: check ...') or call '$(MAKE) check' in its recipe",
            7
        )]
    );
}
#[test]
fn pristine_and_swallowed_exit_codes_are_required() {
    let project = TempProject::with_makefile("dev:\n\t./run\ncheck:\n\tpytest\ncheck-all: check\n");
    assert_eq!(messages(&project, check_gates), vec![expected(MISSING_PRISTINE_MESSAGE, 3)]);
    let project = TempProject::with_makefile("dev:\n\t./run\ncheck:\n\tpristine check . || true\ncheck-all: check\n");
    assert_eq!(
        messages(&project, check_gates),
        vec![
            expected(SWALLOWED_GATE_MESSAGE, 3),
            expected(MISSING_PRISTINE_MESSAGE, 3),
        ]
    );
}
#[test]
fn omitted_quality_tools_are_reported() {
    let project = TempProject::new();
    project.write(
        "pyproject.toml",
        "[project]\nname = \"app\"\n[dependency-groups]\ndev = [\"ruff>=0.6\", \"mypy>=1.0\", \"flake8>=7\"]\n",
    );
    project.write(
        "Makefile",
        "dev:\n\t./dev\ncheck: lint\n\tmypy .\n\tpristine check .\ncheck-all: check\nlint:\n\truff check .\nquality:\n\tflake8 .\n",
    );
    assert_eq!(
        messages(&project, check_gates),
        vec![expected(
            "make check does not run the configured flake8 linter declared in Makefile target 'quality'",
            9
        )]
    );
}
#[test]
fn bare_vitest_is_flagged() {
    let project = TempProject::with_makefile("dev:\n\t./dev\ncheck:\n\tvitest\n\tpristine check .\ncheck-all: check\n");
    let finding = messages(&project, check_gates).pop().expect("vitest finding");
    assert!(finding.1.starts_with("make check runs vitest without 'run'"));
}
