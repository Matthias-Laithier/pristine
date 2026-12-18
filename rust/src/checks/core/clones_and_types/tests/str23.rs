use super::super::duplicate_types::CHECK;
use super::super::function_clones::CHECK as FUNCTION_CHECK;
use super::super::structural_clones::CHECK as STRUCTURAL_CHECK;
use super::support::{PY_ORDER_A, PY_ORDER_B, TS_USER_A, TS_USER_B, check_files, check_in_repo, verification};
use crate::reports::findings::{Finding, Severity};

fn renamed_five(name: &str) -> String {
    format!(
        "from typing import TypedDict\n\nclass {name}(TypedDict):\n    id: str\n    email: str\n    name: str\n    role: str\n    created_at: str\n"
    )
}

#[test]
fn typescript_interface_and_alias_duplicates() {
    let findings = check_files(&CHECK, "str23-ts", &[("src/a.ts", TS_USER_A), ("src/b.tsx", TS_USER_B)]);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].path, "src/a.ts");
    assert_eq!(findings[0].line, 2);
    assert_eq!(findings[0].severity, Severity::Warning);
    assert!(findings[0].message.contains("type User duplicates User at src/b.tsx:1"));
}

#[test]
fn python_models_duplicate_by_name_and_by_fields() {
    let findings = check_files(
        &CHECK,
        "str23-py",
        &[
            ("billing/models.py", PY_ORDER_A),
            ("checkout/models.py", PY_ORDER_B),
            ("accounts/record.py", &renamed_five("UserRecord")),
            ("accounts/dto.py", &renamed_five("UserDTO")),
        ],
    );
    assert_eq!(findings.len(), 2, "{findings:?}");
    assert_eq!(findings[0].path, "accounts/dto.py");
    assert_eq!(findings[0].line, 3);
    assert!(findings[0].message.contains("UserRecord at accounts/record.py:3"));
    assert_eq!(findings[1].path, "billing/models.py");
    assert!(findings[1].message.contains("OrderSummary at checkout/models.py:4"));
}

#[test]
fn renamed_four_field_and_low_jaccard_are_exempt() {
    let renamed = "export interface {name} {{\n  id: string;\n  email: string;\n  name: string;\n  role: string;\n}}\n";
    let findings = check_files(
        &CHECK,
        "str23-exempt",
        &[
            ("src/a.ts", &renamed.replace("{name}", "AlphaModel")),
            ("src/b.ts", &renamed.replace("{name}", "BetaModel")),
            (
                "src/c.ts",
                "export interface Account { id: string; email: string; plan: string; }\n",
            ),
            (
                "src/d.ts",
                "export interface Account { id: string; balance: number; currency: string; }\n",
            ),
            ("src/e.ts", "export interface Tiny { id: string; name: string; }\n"),
            ("src/f.ts", "export interface Tiny { id: string; name: string; }\n"),
        ],
    );
    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn generic_names_are_exempt_but_domain_names_are_not() {
    let body = "  id: string;\n  label: string;\n  active: boolean;\n";
    let names = [
        "ButtonProps",
        "AppState",
        "AuthContext",
        "ClientOptions",
        "ServerConfig",
        "Payload",
        "Response",
        "OrderPayload",
    ];
    let source: String = names
        .iter()
        .map(|name| format!("export interface {name} {{\n{body}}}\n"))
        .collect();
    let findings = check_files(&CHECK, "str23-generic", &[("src/a.ts", &source), ("src/b.ts", &source)]);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert!(findings[0].message.contains("OrderPayload"));
}

#[test]
fn exempt_paths_declarations_and_generated_headers() {
    let files = [
        "src/user.ts",
        "src/user.d.ts",
        "src/user.test.ts",
        "tests/user.ts",
        "migrations/user.ts",
        "generated/user.ts",
        "stories/user.ts",
        "fixtures/user.ts",
        "examples/user.ts",
        "scripts/user.ts",
        "src/plain.js",
    ];
    let mut fixtures: Vec<(&str, &str)> = files.iter().map(|path| (*path, TS_USER_B)).collect();
    let generated = format!("// @generated\n{TS_USER_B}");
    fixtures.push(("src/auto.ts", &generated));
    assert!(check_files(&CHECK, "str23-paths", &fixtures).is_empty());
}

#[test]
fn isolated_features_and_inheritance_and_manifest_roots_are_exempt() {
    let invoice =
        "export interface Invoice extends Base{suffix} {{\n  id: string;\n  total: number;\n  paid: boolean;\n}}\n";
    let findings = check_files(
        &CHECK,
        "str23-boundaries",
        &[
            ("pristine.toml", "isolated = [\"features/*\"]\n"),
            ("features/alpha/model.ts", TS_USER_B),
            ("features/beta/model.ts", TS_USER_B),
            ("src/ext_a.ts", &invoice.replace("{suffix}", "A")),
            ("src/ext_b.ts", &invoice.replace("{suffix}", "B")),
            ("svc_a/pyproject.toml", "[project]\nname = 'a'\n"),
            ("svc_a/order.py", PY_ORDER_A),
            ("svc_b/pyproject.toml", "[project]\nname = 'b'\n"),
            ("svc_b/order.py", PY_ORDER_B),
        ],
    );
    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn reports_once_per_group_and_respects_checked_scope() {
    let files = [
        ("src/a.ts", TS_USER_B),
        ("src/b.ts", TS_USER_B),
        ("src/c.ts", TS_USER_B),
        ("src/other.ts", "export const VERSION = 1;\n"),
    ];
    let scoped = check_in_repo(&CHECK, "str23-scope", &files, &["src/c.ts", "src/a.ts", "src/b.ts"]);
    assert_eq!(scoped.len(), 1, "{scoped:?}");
    assert_eq!(scoped[0].path, "src/a.ts");
    assert!(scoped[0].message.contains("User at src/b.ts:1, User at src/c.ts:1"));
    let single = check_in_repo(&CHECK, "str23-single", &files, &["src/b.ts"]);
    assert_eq!(single.len(), 1, "{single:?}");
    assert_eq!(single[0].path, "src/b.ts");
    assert!(single[0].message.contains("User at src/a.ts:1, User at src/c.ts:1"));
    assert!(check_in_repo(&CHECK, "str23-nothing", &files, &["src/other.ts"]).is_empty());
}

fn union_verification(findings: &[Finding]) -> Vec<&Finding> {
    let mut all = verification(findings, "STR-10");
    all.extend(verification(findings, "STR-22"));
    all
}

#[test]
fn modern_ts_and_tsx_constructs_produce_no_verification_findings() {
    let findings = super::support::checks_in_repo(
        &[&FUNCTION_CHECK, &STRUCTURAL_CHECK],
        "modern-scripts",
        &[
            (
                "types.ts",
                "export type * from \"./other\";\nexport type * as NS from \"./ns\";\n",
            ),
            (
                "app.test.tsx",
                "import { vi, test, expect } from \"vitest\";\nvi.mock(\"react\", async (importOriginal) => ({ ...(await importOriginal<typeof import(\"react\")>()) }));\ntest(\"renders\", () => { expect(1 + 1).toBe(2); });\n",
            ),
            (
                "nav.tsx",
                "export function Nav() { return <a href=\"/admin?tab=runs&workflow=sync\">Sync</a>; }\n",
            ),
        ],
    );
    assert!(union_verification(&findings).is_empty(), "{findings:?}");
}
