use super::*;
use crate::project::repository::manifests::parse_toml;
use crate::project::tests_support::TempProject;

fn parse(text: &str) -> Result<RepoContract, ContractError> {
    let document = parse_toml(text).expect("valid TOML");
    parse_contract(&document, "pristine.toml", Some("/repo"))
}
fn error(text: &str) -> String {
    parse(text).expect_err("contract error").message
}
fn assert_errors(sources: &[&str], expected: &[&str]) {
    for (source, expected) in sources.iter().zip(expected) {
        assert_eq!(error(source), *expected);
    }
}
#[test]
fn full_contract_collects_rule_globs() {
    let contract = parse(concat!(
        "exclude = [\"generated\"]\nservice_dirs = [\"services\"]\nlayers = [\"domain\"]\nisolated = [\"src/features/*\"]\n",
        "[[boundaries]]\nfrom = \"src/domain/**\"\nforbid = [\"src/web/**\"]\nreason = \"layering\"\n",
        "[[ownership]]\nonly_in = [\"src/db/**\"]\ncalls = [\"execute\"]\nimports = [\"sqlite3\"]\n",
    ))
    .expect("valid contract");
    assert_eq!(contract.exclude, vec!["generated"]);
    assert_eq!(contract.isolated, vec!["src/features/*"]);
    assert_eq!(contract.boundaries.len(), 1);
    assert_eq!(contract.boundaries[0].forbid, vec!["src/web/**"]);
    assert_eq!(contract.ownership[0].only_in, vec!["src/db/**"]);
}
#[test]
fn unknown_and_malformed_keys_are_rejected() {
    assert_errors(
        &[
            "unknown_option = true\n",
            "[[boundaries]]\nfrom = \"src/**\"\nforbid = [\"web/**\"]\nextra = 1\n",
            "exclude = \"src\"\n",
            "service_dirs = [1]\n",
            "boundaries = \"src\"\n",
        ],
        &[
            "unknown key in pristine contract: unknown_option",
            "unknown key in boundaries[0]: extra",
            "pristine contract.exclude must be a list of non-empty strings",
            "pristine contract.service_dirs must be a list of non-empty strings",
            "boundaries must be a list of tables",
        ],
    );
}
#[test]
fn boundary_and_ownership_requirements_are_enforced() {
    assert_errors(
        &[
            "[[boundaries]]\nforbid = [\"web/**\"]\n",
            "[[boundaries]]\nfrom = \"src/**\"\nforbid = []\n",
            "[[boundaries]]\nfrom = \"src/**\"\nforbid = [\"web/**\"]\nreason = 1\n",
            "[[ownership]]\nonly_in = []\nimports = [\"os\"]\n",
            "[[ownership]]\nonly_in = [\"src/**\"]\n",
            "[[forbidden_imports]]\nreason = \"x\"\n",
        ],
        &[
            "boundaries[0].from must be a non-empty string",
            "boundaries[0].forbid must list at least one glob pattern",
            "boundaries[0].reason must be a string",
            "ownership[0].only_in must list at least one glob pattern",
            "ownership[0] must list at least one of calls or imports",
            "forbidden_imports[0].module must be a non-empty string",
        ],
    );
}
#[test]
fn pyproject_section_is_loaded_and_must_be_a_table() {
    let project = TempProject::new();
    project.write(
        "pyproject.toml",
        "[project]\nname = \"app\"\n[tool.pristine]\nisolated = [\"src/feature/*\"]\n",
    );
    let contract = load_contract(&project.path()).expect("contract");
    assert_eq!(contract.isolated, vec!["src/feature/*"]);
    assert!(
        contract
            .source_path
            .as_deref()
            .is_some_and(|path| path.ends_with("pyproject.toml"))
    );
    project.write("pyproject.toml", "[tool]\npristine = \"yes\"\n");
    let error = load_contract(&project.path()).expect_err("invalid section");
    assert_eq!(error.message, "[tool.pristine] must be a TOML table");
}
#[test]
fn contract_discovery_handles_precedence_absence_and_invalid_toml() {
    let project = TempProject::with_files(&[
        ("pristine.toml", "isolated = [\"src/**\"]\n"),
        ("pyproject.toml", "[tool.pristine]\nisolated = [\"web/**\"]\n"),
    ]);
    let contract = load_contract(&project.path()).expect("contract");
    assert!(
        contract
            .source_path
            .as_deref()
            .is_some_and(|path| path.ends_with("pristine.toml"))
    );
    assert_eq!(contract.isolated, vec!["src/**"]);
    let project = TempProject::with_files(&[("pyproject.toml", "[project]\nname = \"app\"\n")]);
    let contract = load_contract(&project.path()).expect("contract");
    assert!(contract.source_path.is_none());
    assert!(contract.isolated.is_empty());
    project.write("pristine.toml", "exclude = [\n");
    let error = load_contract(&project.path()).expect_err("invalid TOML");
    assert!(error.message.contains("invalid TOML in "));
    assert!(!error.message.contains('\n'));
}
