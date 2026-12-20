use super::CHECK;
use crate::checks::core::test_support::{Case, assert_cases};
use crate::syntax::Language;

const EMPTY_BODY_CASES: &[Case] = &[
    (
        "values.py",
        Language::Python,
        "class Empty:\n    \"\"\"Doc.\"\"\"\n\ndef empty() -> None:\n    \"\"\"Doc.\"\"\"\n\nclass WithMethod:\n    def run(self) -> None:\n        \"\"\"Doc.\"\"\"\n",
        &[(1, "error"), (4, "error"), (8, "error")],
    ),
    (
        "values.py",
        Language::Python,
        "class Marker:\n    pass\n\ndef marker() -> None:\n    ...\n\nclass Documented:\n    \"\"\"Doc.\"\"\"\n    pass\n\ndef documented() -> None:\n    \"\"\"Doc.\"\"\"\n    ...\n\ndef real() -> int:\n    return 1\n",
        &[],
    ),
    (
        "values.py",
        Language::Python,
        "@mcp.tool()\ndef published() -> None:\n    \"\"\"Doc.\"\"\"\n\ndef outer() -> None:\n    class Inner:\n        \"\"\"Doc.\"\"\"\n    def inner() -> None:\n        \"\"\"Doc.\"\"\"\n",
        &[(2, "error"), (6, "error"), (8, "error")],
    ),
    (
        "values.py",
        Language::Python,
        "def empty() -> None:\n    \"\"\"Doc.\"\"\"\n    # a note\n",
        &[(1, "error")],
    ),
    (
        "values.py",
        Language::Python,
        "class Marker: pass\ndef marker() -> None: ...\n",
        &[],
    ),
    (
        "empty.ts",
        Language::TypeScript,
        "class Empty {}\nfunction empty() {}\n",
        &[],
    ),
];

#[test]
fn flags_docstring_only_bodies_and_allows_intentional_empties() {
    assert_cases(&CHECK, EMPTY_BODY_CASES);
}
