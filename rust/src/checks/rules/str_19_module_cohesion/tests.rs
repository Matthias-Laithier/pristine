use rustc_hash::FxHashMap;

use crate::checks::core::placement::common::test_support::{
    TempRepo, context, no_outcomes, owned_files, owned_fixture,
};
use crate::checks::definitions::PathCheckContext;
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{CheckedOutcome, Outcome};

use super::{check_module_cohesion, check_module_cohesion_at};

const SMALL_TS: &str = "export const s1 = 1;\nexport const s2 = 2;\nexport const s3 = 3;\n";
const SMALL_A: &str = "import { s1 } from '../shared/small';\nexport const a = s1;\n";
const SMALL_B: &str = "import { s2 } from '../shared/small';\nexport const b = s2;\n";
const COUPLED: &str = "def _norm(v: str) -> str:\n    return v.strip()\ndef a1(v: str) -> str:\n    return _norm(v)\ndef a2(v: str) -> str:\n    return a1(v)\ndef b1(v: str) -> str:\n    return _norm(v)\ndef b2(v: str) -> str:\n    return b1(v)\n";
const COUPLED_A: &str = "from src.shared.coupled import a2\nX = a2('x')\n";
const COUPLED_B: &str = "from src.shared.coupled import b2\nY = b2('y')\n";
const TEST_IMPORT: &str = "from src.shared.mixed import a2, b2\nassert a2() + b2() == 3\n";
const CO: &str =
    "export const a1 = 1;\nexport const a2 = () => a1;\nexport const b1 = 2;\nexport const b2 = () => b1;\n";
const AUTH: &str = "import { a2 } from '../shared/co';\nexport const x = a2();\n";
const BILLING: &str = "import { b2 } from '../shared/co';\nexport const y = b2();\n";
const BOTH: &str = "import * as co from '../shared/co';\nexport const z = co.a2() + co.b2();\n";
const FIRST: &str = "import { a2 } from '../shared/overlap';\nexport const x = a2();\n";
const SECOND: &str = "import { b2 } from '../shared/overlap';\nexport const y = b2();\n";
const MIXED_TS: &str = "export interface AuthToken { value: string; }\nexport function makeToken(value: string): AuthToken { return { value }; }\nexport const taxRate = 0.2;\nexport function withTax(amount: number): number { return amount * (1 + taxRate); }\n";
const LOGIN_TS: &str = "import { makeToken } from '../shared/mixed';\nexport const t = makeToken('x');\n";
const PAY_TS: &str = "import { withTax } from '../shared/mixed';\nexport const p = withTax(10);\n";

const MASK_FILES: &[(&str, &str)] = &[
    ("src/shared/co.ts", CO),
    ("src/auth/use.ts", AUTH),
    ("src/billing/use.ts", BILLING),
    ("src/orders/both.ts", BOTH),
    ("src/shared/overlap.ts", CO),
    ("src/orders/first.ts", FIRST),
    ("src/orders/second.ts", SECOND),
];

fn module(groups: &[&str]) -> String {
    groups
        .iter()
        .map(|group| format!("def {group}1() -> int:\n    return 1\ndef {group}2() -> int:\n    return {group}1()\n"))
        .collect()
}

fn consumer(module_name: &str, symbol: &str, binding: &str) -> String {
    format!("from src.shared.{module_name} import {symbol}\n{binding} = {symbol}()\n")
}

fn run(repo: &TempRepo, paths: &[String]) -> Vec<Finding> {
    let outcomes = no_outcomes();
    check_module_cohesion_at(&context(paths, &outcomes), repo.root())
}

fn python_files(module_name: &str, source: &str, consumers: &[(&str, String)]) -> Vec<(String, String)> {
    let mut files = vec![
        ("src/__init__.py".to_string(), String::new()),
        ("src/shared/__init__.py".to_string(), String::new()),
        (format!("src/shared/{module_name}.py"), source.to_string()),
    ];
    files.extend(consumers.iter().map(|(path, text)| ((*path).to_string(), text.clone())));
    files
}

#[test]
fn skips_empty_and_excluded_targets() {
    let files = vec!["pkg/__init__.py".to_string(), "types/api.d.ts".to_string()];
    let outcomes = FxHashMap::default();
    let findings = check_module_cohesion(&PathCheckContext {
        files: &files,
        outcomes: &outcomes,
        graph_files: None,
    });
    assert!(findings.is_empty());
}

#[test]
fn flags_python_symbol_groups_with_warning_severity() {
    let files = python_files(
        "mixed",
        &module(&["a", "b"]),
        &[
            ("src/auth/login.py", consumer("mixed", "a2", "X")),
            ("src/billing/invoice.py", consumer("mixed", "b2", "Y")),
        ],
    );
    let (repo, paths) = owned_fixture("cohesion-python", &files);
    let findings = run(&repo, &paths);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].severity, Severity::Warning);
    assert_eq!(
        findings[0].message,
        "module 'src/shared/mixed.py' holds 2 unrelated symbol groups used by disjoint directories; split into focused modules"
    );
}

#[test]
fn flags_three_disjoint_python_groups_as_error() {
    let files = python_files(
        "kitchen_sink",
        &module(&["a", "b", "c"]),
        &[
            ("src/alpha/use.py", consumer("kitchen_sink", "a2", "A")),
            ("src/beta/use.py", consumer("kitchen_sink", "b2", "B")),
            ("src/gamma/use.py", consumer("kitchen_sink", "c2", "C")),
        ],
    );
    let (repo, paths) = owned_fixture("cohesion-three", &files);
    let findings = run(&repo, &paths);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].severity, Severity::Error);
    assert!(findings[0].message.contains("holds 3 unrelated symbol groups"));
}

#[test]
fn allows_private_helpers_overlap_and_small_modules() {
    let files = owned_files(&[
        ("src/shared/coupled.py", COUPLED),
        ("src/auth/use.py", COUPLED_A),
        ("src/billing/use.py", COUPLED_B),
        ("src/shared/small.ts", SMALL_TS),
        ("src/alpha/u.ts", SMALL_A),
        ("src/beta/u.ts", SMALL_B),
    ]);
    let (repo, paths) = owned_fixture("cohesion-allowed", &files);
    assert!(run(&repo, &paths).is_empty());
}

#[test]
fn reuses_cohesion_facts_from_checked_outcomes() {
    let files = python_files(
        "mixed",
        &module(&["a", "b"]),
        &[
            ("src/auth/login.py", consumer("mixed", "a2", "X")),
            ("src/billing/invoice.py", consumer("mixed", "b2", "Y")),
        ],
    );
    let (repo, paths) = owned_fixture("cohesion-outcomes", &files);
    let mut outcomes = no_outcomes();
    let mut checked = CheckedOutcome::new(Vec::new());
    checked.cohesion_facts = Some(("a1,a2|b1,b2".to_string(), String::new()));
    outcomes.insert("src/shared/mixed.py".to_string(), Outcome::checked(checked));
    assert_eq!(
        check_module_cohesion_at(&context(&paths, &outcomes), repo.root()).len(),
        1
    );
    let Some(Outcome::Checked(checked)) = outcomes.get_mut("src/shared/mixed.py") else {
        panic!("checked outcome");
    };
    checked.cohesion_facts = Some((String::new(), String::new()));
    assert!(check_module_cohesion_at(&context(&paths, &outcomes), repo.root()).is_empty());
}

#[test]
fn test_coimport_does_not_mask_production_split() {
    let mut files = python_files(
        "mixed",
        &module(&["a", "b"]),
        &[
            ("src/auth/login.py", consumer("mixed", "a2", "X")),
            ("src/billing/invoice.py", consumer("mixed", "b2", "Y")),
        ],
    );
    files.push(("tests/test_mixed.py".to_string(), TEST_IMPORT.to_string()));
    let (repo, paths) = owned_fixture("cohesion-test-import", &files);
    let findings = run(&repo, &paths);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].path, "src/shared/mixed.py");
}

#[test]
fn flags_typescript_mixed_concerns() {
    let files = owned_files(&[
        ("src/shared/mixed.ts", MIXED_TS),
        ("src/auth/login.ts", LOGIN_TS),
        ("src/billing/pay.ts", PAY_TS),
    ]);
    let (repo, paths) = owned_fixture("cohesion-script", &files);
    let findings = run(&repo, &paths);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].path, "src/shared/mixed.ts");
    assert_eq!(findings[0].severity, Severity::Warning);
}

#[test]
fn namespace_coimport_and_overlapping_directories_mask_splits() {
    let (repo, paths) = owned_fixture("cohesion-masks", &owned_files(MASK_FILES));
    assert!(run(&repo, &paths).is_empty());
}
