use super::CHECK;
use crate::checks::core::test_support::{finding_lines, run_check_at};
use crate::syntax::Language;

const MATCH: &str = "def one(value):\n    match value:\n        case 1:\n            pass\n\nmatch = 1\n";

#[test]
fn banned_match_rules() {
    assert_eq!(
        finding_lines(&run_check_at(&CHECK, "flow.py", MATCH, Language::Python, false)),
        [2]
    );
    assert!(
        run_check_at(
            &CHECK,
            "flow.ts",
            "const match = value.match(/a/);\n",
            Language::TypeScript,
            false
        )
        .is_empty()
    );
}
