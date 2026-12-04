from tests.conftest import RunPristine, rule_findings


def test_flags_nested_react_components_in_tsx(run_pristine: RunPristine) -> None:
    source = (
        "export function Parent() {\n"
        "  function Child() {\n"
        "    return <span>inner</span>;\n"
        "  }\n"
        "  const InlineCard = () => <div>card</div>;\n"
        "  const formatLabel = () => 'plain';\n"
        "  return <div><Child /><InlineCard />{formatLabel()}</div>;\n"
        "}\n"
        "function Sibling() {\n"
        "  return <span>ok</span>;\n"
        "}\n"
        "export const Other = Sibling;\n"
    )
    exit_code, report = run_pristine({"Parent.tsx": source})
    assert exit_code == 1
    assert rule_findings(report, "STR-13") == [(2, "error"), (5, "error")]


def test_flags_nested_components_inside_memo_and_forward_ref(run_pristine: RunPristine) -> None:
    source = (
        "import { memo, forwardRef } from 'react';\n"
        "export const Outer = memo(forwardRef((_props, _ref) => {\n"
        "  const Inner = memo(() => <span>nested</span>);\n"
        "  return <div><Inner /></div>;\n"
        "}));\n"
    )
    exit_code, report = run_pristine({"Outer.tsx": source})
    assert exit_code == 1
    assert rule_findings(report, "STR-13") == [(3, "error")]


def test_flags_nested_component_inside_default_exported_memo(run_pristine: RunPristine) -> None:
    source = (
        "import { memo } from 'react';\n"
        "export default memo(() => {\n"
        "  const Inner = () => <span>nested</span>;\n"
        "  return <div><Inner /></div>;\n"
        "});\n"
    )
    exit_code, report = run_pristine({"DefaultOuter.tsx": source})
    assert exit_code == 1
    assert rule_findings(report, "STR-13") == [(3, "error")]
