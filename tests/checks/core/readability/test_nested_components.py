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
