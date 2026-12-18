use super::parsing::{Case, assert_cases};
use crate::checks::core::readability_basic::definitions::{COMPONENTS_CHECK, EMPTY_BODIES_CHECK};
use crate::syntax::Language;

const COMPONENT_CASES: &[Case] = &[
    (
        "Parent.tsx",
        Language::Tsx,
        concat!(
            "export function Parent() {\n  function Child() {\n    return <span>inner</span>;\n  }\n",
            "  const InlineCard = () => <div>card</div>;\n  const formatLabel = () => 'plain';\n",
            "  return <div><Child /><InlineCard />{formatLabel()}</div>;\n}\nfunction Sibling() {\n",
            "  return <span>ok</span>;\n}\nexport const Other = Sibling;\n"
        ),
        &[(2, "error"), (5, "error")],
    ),
    (
        "Outer.tsx",
        Language::Tsx,
        "import { memo, forwardRef } from 'react';\nexport const Outer = memo(forwardRef((_props, _ref) => {\n  const Inner = memo(() => <span>nested</span>);\n  return <div><Inner /></div>;\n}));\n",
        &[(3, "error")],
    ),
    (
        "DefaultOuter.tsx",
        Language::Tsx,
        "import { memo } from 'react';\nexport default memo(() => {\n  const Inner = () => <span>nested</span>;\n  return <div><Inner /></div>;\n});\n",
        &[(3, "error")],
    ),
];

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
fn flags_nested_react_components() {
    assert_cases(&COMPONENTS_CHECK, COMPONENT_CASES);
}

#[test]
fn flags_docstring_only_bodies_and_allows_intentional_empties() {
    assert_cases(&EMPTY_BODIES_CHECK, EMPTY_BODY_CASES);
}
