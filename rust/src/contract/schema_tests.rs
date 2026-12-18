use super::*;

const FULL_CONTRACT: &str = r#"
exclude = [" generated/** "]
service_dirs = ["adapters"]
layers = ["api", "domain"]
isolated = ["features/*"]
path_files = ["src/paths.py"]
entrypoints = ["src/main.py"]

[[boundaries]]
from = " src/domain/** "
forbid = ["src/api/**"]
reason = " keep domain pure "

[[forbidden_imports]]
module = " requests "
reason = " use httpx "
allow_in = ["adapters/**"]

[[ownership]]
only_in = ["src/db/**"]
calls = ["connect"]
imports = ["sqlite3"]
reason = " database only "
"#;

const BOUNDARY_CASES: &[(&str, &str)] = &[
    (
        "[[boundaries]]\nfrom = \"a\"\nforbid = []\n",
        "boundaries[0].forbid must list at least one glob pattern",
    ),
    (
        "[[boundaries]]\nforbid = [\"b\"]\n",
        "boundaries[0].from must be a non-empty string",
    ),
    (
        "[[boundaries]]\nfrom = \"a\"\nforbid = \"b\"\n",
        "boundaries[0].forbid must be a list of non-empty strings",
    ),
    (
        "[[boundaries]]\nfrom = \"a\"\nforbid = [\"b\"]\nreason = 1\n",
        "boundaries[0].reason must be a string",
    ),
    (
        "[[boundaries]]\nfrom = \"a\"\nforbid = [\"b\"]\nextra = true\n",
        "unknown key in boundaries[0]: extra",
    ),
];

fn parse(text: &str) -> Result<Contract, ContractError> {
    let document = text.parse::<Value>().expect("valid test TOML");
    parse_contract(document.as_table().expect("TOML table"), "pristine.toml", Some("/repo"))
}

#[test]
fn parses_every_contract_field_and_trims_strings() {
    let contract = parse(FULL_CONTRACT).expect("valid contract");
    assert_eq!(contract.source_path.as_deref(), Some("pristine.toml"));
    assert_eq!(contract.root_dir.as_deref(), Some("/repo"));
    assert_eq!(contract.exclude, ["generated/**"]);
    assert_eq!(contract.service_dirs, ["adapters"]);
    assert_eq!(contract.layers, ["api", "domain"]);
    assert_eq!(contract.isolated, ["features/*"]);
    assert_eq!(contract.path_files, ["src/paths.py"]);
    assert_eq!(contract.entrypoints, ["src/main.py"]);
    assert_eq!(contract.boundaries[0].source, "src/domain/**");
    assert_eq!(contract.boundaries[0].forbid, ["src/api/**"]);
    assert_eq!(contract.boundaries[0].reason, "keep domain pure");
    assert_eq!(contract.forbidden_imports[0].module, "requests");
    assert_eq!(contract.forbidden_imports[0].allow_in, ["adapters/**"]);
    assert_eq!(contract.ownership[0].only_in, ["src/db/**"]);
    assert_eq!(contract.ownership[0].calls, ["connect"]);
    assert_eq!(contract.ownership[0].imports, ["sqlite3"]);
    assert!(contract.has_architecture_rules());
}

#[test]
fn empty_contracts_and_unknown_keys_are_reported() {
    let contract = parse("").expect("empty contract");
    assert!(!contract.has_architecture_rules());
    assert!(contract.boundaries.is_empty());
    assert!(contract.ownership.is_empty());
    let error = parse("zeta = 1\nalpha = 2\n").expect_err("unknown keys");
    assert_eq!(error.path, "pristine.toml");
    assert_eq!(error.message, "unknown key in pristine contract: alpha, zeta");
    assert_eq!(error.to_string(), error.message);
}

#[test]
fn validates_top_level_lists_and_boundary_rules() {
    for text in ["exclude = 123\n", "layers = [\"ok\", \" \"]\n", "isolated = [1]\n"] {
        let error = parse(text).expect_err("invalid list");
        assert!(error.message.ends_with("must be a list of non-empty strings"));
    }
    let error = parse("exclude = 123\n").expect_err("invalid exclude");
    assert_eq!(
        error.message,
        "pristine contract.exclude must be a list of non-empty strings"
    );
    for &(text, message) in BOUNDARY_CASES {
        assert_eq!(parse(text).expect_err("invalid boundary").message, message);
    }
}

#[test]
fn validates_rule_and_table_lists() {
    let forbidden = parse("[[forbidden_imports]]\nreason = \"x\"\n").expect_err("missing module");
    assert_eq!(
        forbidden.message,
        "forbidden_imports[0].module must be a non-empty string"
    );
    let ownership = parse("[[ownership]]\ncalls = [\"f\"]\n").expect_err("missing only_in");
    assert_eq!(
        ownership.message,
        "ownership[0].only_in must list at least one glob pattern"
    );
    let ownership = parse("[[ownership]]\nonly_in = [\"db/**\"]\n").expect_err("missing actions");
    assert_eq!(
        ownership.message,
        "ownership[0] must list at least one of calls or imports"
    );
    let error = parse("boundaries = 1\n").expect_err("invalid boundaries");
    assert_eq!(error.message, "boundaries must be a list of tables");
    let error = parse("ownership = [1]\n").expect_err("invalid ownership");
    assert_eq!(error.message, "ownership must be a list of tables");
}
