use super::CHECK;
use crate::checks::core::test_support::{Case, assert_cases};
use crate::syntax::Language;

const COMPONENT_CASES: &[Case] = &[
    (
        "Parent.tsx",
        Language::Tsx,
        concat!(
            "export function Parent() {\n  function Child() {\n    return <span>inner</span>;\n  }\n  const InlineCard = () => <div>card</div>;\n  const formatLabel = () => 'plain';\n",
            "  return <div><Child /><InlineCard />{formatLabel()}</div>;\n}\nfunction Sibling() {\n  return <span>ok</span>;\n}\nexport const Other = Sibling;\n"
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

#[test]
fn flags_nested_react_components() {
    assert_cases(&CHECK, COMPONENT_CASES);
}
