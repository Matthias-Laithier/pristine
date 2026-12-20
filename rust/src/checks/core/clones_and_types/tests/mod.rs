mod expansion;
mod script;
pub(crate) mod support;

use crate::checks::registry::path_checks;
use crate::checks::rules::str_10_function_clones::CHECK as FUNCTION_CHECK;
use crate::checks::rules::str_22_structural_clones::CHECK as STRUCTURAL_CHECK;
use crate::reports::findings::Finding;

use support::verification;

#[test]
fn registers_the_three_clone_and_type_checks() {
    let selected: Vec<(&str, &str)> = path_checks()
        .iter()
        .filter(|check| matches!(check.check_id, "STR-10" | "STR-22" | "STR-23"))
        .map(|check| (check.check_id, check.title))
        .collect();
    assert_eq!(
        selected,
        [
            ("STR-10", "Identical Function Bodies"),
            ("STR-22", "Structural Function Clones"),
            ("STR-23", "Duplicate Type and Model Definitions"),
        ]
    );
}

fn union_verification(findings: &[Finding]) -> Vec<&Finding> {
    let mut all = verification(findings, "STR-10");
    all.extend(verification(findings, "STR-22"));
    all
}

#[test]
fn modern_ts_and_tsx_constructs_produce_no_verification_findings() {
    let findings = support::checks_in_repo(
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
