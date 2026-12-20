use rustc_hash::FxHashMap;

use super as contract_strings;
use crate::checks::composition::architecture_b::tests::support::{
    Finding, RepoCase, Severity, TempRepo, assert_locations, cases, check_repo_cases, fixtures, git_repo, repo,
};
use crate::reports::outcomes::{CheckedOutcome, Outcome};

static EXTRACT_SOURCE: &str = concat!(
    "const tok = localStorage.getItem(\"auth_token\");\n",
    "const res = fetch(\"/api/users\");\n",
    "const q = { queryKey: [\"user-profile\"] };\n",
    "bus.emit(\"order.created\", {});\n",
    "// localStorage.getItem(\"ignored_comment\");\n",
    "/* fetch(\"/api/ignored\"); */\n",
);
static SCRIPT_FILES: &[(&str, &str)] = fixtures![
    "src/a.ts" => concat!(
        "const tok = localStorage.getItem(\"auth_token\");\n",
        "const res = fetch(\"/api/users\");\n",
        "const q = { queryKey: [\"user-profile\"] };\n",
        "bus.emit(\"order.created\", { tok, res, q });\n"
    ),
    "src/b.tsx" => concat!(
        "sessionStorage.setItem(\"auth_token\", \"v\");\n",
        "fetch(\"/api/users\");\n",
        "const q = { queryKey: [\"user-profile\"] };\n",
        "bus.subscribe(\"order.created\", () => {});\n"
    ),
];
static PYTHON_FILES: &[(&str, &str)] = fixtures![
    "app/orders.py" => "@router.get(\"/v1/orders/{id}\")\ndef get_order() -> None:\n    bus.publish(\"invoice.paid\")\n",
    "app/billing.py" => "@app.post(\"/v1/orders/{id}\")\ndef pay_order() -> None:\n    bus.subscribe(\"invoice.paid\")\n",
];
static KEY_FILES: &[(&str, &str)] = fixtures![
    "src/a.ts" => "localStorage.getItem(\"user_session\");\n",
    "src/b.ts" => "export const q = { queryKey: [\"user_session\"] };\n",
    "app/routes.py" => "@app.get(\"/api/single\")\ndef single() -> None:\n    return None\n",
    "web/client.ts" => "fetch(\"/api/single\");\n",
];
static FAMILY_CASES: &[RepoCase<'static>] = cases![
    "dep13-scripts" => (SCRIPT_FILES, &[
        ("src/a.ts", 1, Severity::Warning),
        ("src/a.ts", 2, Severity::Warning),
        ("src/a.ts", 3, Severity::Warning),
        ("src/a.ts", 4, Severity::Warning),
        ("src/b.tsx", 1, Severity::Warning),
        ("src/b.tsx", 2, Severity::Warning),
        ("src/b.tsx", 3, Severity::Warning),
        ("src/b.tsx", 4, Severity::Warning),
    ]),
    "dep13-python" => (PYTHON_FILES, &[
        ("app/billing.py", 1, Severity::Warning),
        ("app/billing.py", 3, Severity::Warning),
        ("app/orders.py", 1, Severity::Warning),
        ("app/orders.py", 3, Severity::Warning),
    ]),
    "dep13-keys" => (KEY_FILES, &[]),
];

fn run(repo: &TempRepo) -> Vec<Finding> {
    let paths = repo.code_paths();
    contract_strings::run_at(&paths, &repo.current, &FxHashMap::default())
}

#[test]
fn duplicate_families_and_language_keys() {
    check_repo_cases(FAMILY_CASES, run);
}

#[test]
fn extracts_literals_and_skips_comments_and_exemptions() {
    let hits = contract_strings::extract_contract_hits("src/a.ts", EXTRACT_SOURCE);
    let simplified: Vec<(&str, &str, usize)> = hits
        .iter()
        .map(|(kind, value, line)| (kind.as_str(), value.as_str(), *line))
        .collect();
    assert_eq!(
        simplified,
        [
            ("storage", "auth_token", 1),
            ("route", "/api/users", 2),
            ("queryKey", "user-profile", 3),
            ("event", "order.created", 4),
        ]
    );
    assert!(contract_strings::extract_contract_hits("src/constants.ts", EXTRACT_SOURCE).is_empty());
    assert!(contract_strings::extract_contract_hits("tests/a.test.ts", EXTRACT_SOURCE).is_empty());
    assert!(contract_strings::extract_contract_hits("src/a.ts", "localStorage.getItem(\"abc\");").is_empty());
}

#[test]
fn duplicate_messages() {
    let repo = repo("dep13-scripts", SCRIPT_FILES);
    let findings = run(&repo);
    assert!(findings.iter().any(|finding| {
        finding
            .message
            .contains("contract literal 'auth_token' is hardcoded in 2 files")
    }));
}

#[test]
fn subset_uses_repository_occurrences_and_cached_hits() {
    let repo = git_repo(
        "dep13-subset",
        fixtures![
            "src/a.ts" => "localStorage.getItem(\"session_id\");\n",
            "src/b.ts" => "localStorage.removeItem(\"session_id\");\n",
        ],
    );
    let checked = repo.paths(&["src/a.ts"]);
    let findings = contract_strings::run_at(&checked, &repo.current, &FxHashMap::default());
    assert_locations(&findings, &[("src/a.ts", 1, Severity::Warning)]);
    assert!(findings[0].message.contains("hardcoded in 2 files"));
}

#[test]
fn cached_hits_match_full_reparse() {
    let cached = repo(
        "dep13-cache",
        fixtures![
            "src/a.ts" => "export const a = 1;\n",
            "src/b.ts" => "export const b = 2;\n",
        ],
    );
    let paths = cached.code_paths();
    let mut outcomes = FxHashMap::default();
    for path in &paths {
        let mut outcome = CheckedOutcome::new(Vec::new());
        outcome.contract_hits = Some(vec![("storage".to_string(), "cached_key".to_string(), 7)]);
        outcomes.insert(path.clone(), Outcome::checked(outcome));
    }
    let findings = contract_strings::run_at(&paths, &cached.current, &outcomes);
    assert_locations(
        &findings,
        &[("src/a.ts", 7, Severity::Warning), ("src/b.ts", 7, Severity::Warning)],
    );
}
