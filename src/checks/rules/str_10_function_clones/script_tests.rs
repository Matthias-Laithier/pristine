use crate::checks::core::clones_and_types::script::SYNTAX_RECOVERY_REASON;
use crate::checks::core::clones_and_types::tests::support::{
    SCRIPT_BODY, check_files, code_findings, only, verification,
};

use super::CHECK;

#[test]
fn script_functions_and_arrows_clone_across_files() {
    for suffix in ["js", "ts", "tsx", "mjs", "mts"] {
        let first = format!("invoice.{suffix}");
        let second = format!("orders.{suffix}");
        let invoice = format!("export function settle(order) {{ {SCRIPT_BODY} }}\n");
        let orders = format!("export const finish = (order) => {{ {SCRIPT_BODY} }};\n");
        let findings = check_files(&CHECK, "str10-script", &[(&first, &invoice), (&second, &orders)]);
        let found = only(&findings, "STR-10");
        assert_eq!(found.path, first, "{suffix}");
        assert!(found.message.contains(&format!("finish at {second}:1")));
    }
}

#[test]
fn script_requires_exact_syntax_to_report_clones() {
    let base = format!("export function settle(order) {{ {SCRIPT_BODY} }}\n");
    let variants = [SCRIPT_BODY.replace("total", "sum"), SCRIPT_BODY.to_string()];
    for (index, body) in variants.iter().enumerate() {
        let variant = format!("export const finish = (order) => {{ {body} }};\n");
        let findings = check_files(
            &CHECK,
            "str10-script-syntax",
            &[("invoice.ts", &base), ("orders.ts", &variant)],
        );
        let expected = usize::from(index == 1);
        assert_eq!(code_findings(&findings, "STR-10").len(), expected);
    }
}

#[test]
fn script_reports_syntax_recovery_gaps() {
    let base = format!("export function settle(order) {{ {SCRIPT_BODY} }}\n");
    let broken = "export function broken( { ;\n";
    let findings = check_files(
        &CHECK,
        "str10-script-broken",
        &[("invoice.ts", &base), ("broken.ts", broken)],
    );
    let gaps = verification(&findings, "STR-10");
    assert_eq!(gaps.len(), 1, "{findings:?}");
    assert_eq!(gaps[0].path, "broken.ts");
    assert_eq!(gaps[0].message, SYNTAX_RECOVERY_REASON);
}

#[test]
fn script_ignored_paths_and_recovery_gaps() {
    let invoice = format!("export function settle(order) {{ {SCRIPT_BODY} }}\n");
    let orders = format!("export const finish = (order) => {{ {SCRIPT_BODY} }};\n");
    for path in [
        "tests/orders.ts",
        "orders.test.ts",
        "generated/orders.ts",
        "vendor/orders.ts",
    ] {
        let findings = check_files(
            &CHECK,
            "str10-script-exempt",
            &[("invoice.ts", &invoice), (path, &orders)],
        );
        assert!(code_findings(&findings, "STR-10").is_empty(), "{path}");
    }
}
