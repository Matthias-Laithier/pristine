mod checks;

use crate::project::automation::CHECK_ID;
use crate::project::contract::load_contract;
use crate::project::repository::{loading::Project, paths::contains_word};
use crate::project::strictness::annotations::enforcement::python_annotations;
use crate::project::strictness::linting::biome::biome_shortfall;
use crate::project::strictness::linting::cargo::cargo_shortfall;
use crate::project::strictness::linting::ruff::ruff_shortfall;
use crate::project::strictness::linting::typescript::eslint_shortfall;
use crate::reports::findings::{Finding, Severity};

const BROAD_EXCLUDES: &str = "* ** **/*.py **/*.rs **/*.ts **/*.tsx **/*.js src src/* src/** app app/* app/**";
pub fn check_strict_mode(project: &Project) -> Vec<Finding> {
    let mut findings = checks::strict_type_checking(project);
    findings.extend(checks::typescript_strict_advisories(project));
    findings.extend(contract_exclude_shortfall(project));
    findings.extend(ruff_shortfall(project));
    findings.extend(eslint_shortfall(project));
    findings.extend(biome_shortfall(project));
    findings.extend(cargo_shortfall(project));
    findings.extend(python_annotations(project));
    findings
}
fn contract_exclude_shortfall(project: &Project) -> Vec<Finding> {
    let Ok(contract) = load_contract(&project.root) else {
        return Vec::new();
    };
    let Some(source_path) = contract.source_path else {
        return Vec::new();
    };
    let broad: Vec<&String> = contract
        .exclude
        .iter()
        .filter(|pattern| contains_word(BROAD_EXCLUDES, pattern.trim().trim_end_matches('/')))
        .collect();
    if broad.is_empty() {
        return Vec::new();
    }
    let joined = broad
        .iter()
        .map(|pattern| pattern.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    vec![Finding::code(
        source_path,
        1,
        CHECK_ID,
        Severity::Error,
        format!(
            "pristine contract excludes broad source patterns ({joined}); restrict exclude to generated or vendored paths"
        ),
    )]
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::repository::loading::load_project;
    use crate::project::tests_support::{TempProject, messages};

    #[test]
    fn cargo_shortfall_is_wired_into_project_checks() {
        let project = TempProject::with_files(&[
            ("Cargo.toml", "[package]\nname = \"app\"\n"),
            ("Makefile", "check:\n\tcargo clippy\n"),
        ]);
        let messages = messages(&project, check_strict_mode);
        assert_eq!(messages.len(), 1);
        assert!(messages[0].contains("cargo clippy does not deny warnings"));
    }
    #[test]
    fn broad_rust_source_excludes_are_rejected() {
        let project = TempProject::with_files(&[("pristine.toml", "exclude = [\"**/*.rs\"]\n")]);
        let loaded = load_project(&project.path());
        let findings = contract_exclude_shortfall(&loaded);
        assert_eq!(findings.len(), 1);
        assert!(findings[0].message.contains("**/*.rs"));
    }
}
