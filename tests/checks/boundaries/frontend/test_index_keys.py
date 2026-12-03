from tests.conftest import RunPristine, rule_findings


def test_flags_array_index_as_react_key_and_allows_item_id(run_pristine: RunPristine) -> None:
    source = (
        "interface Item { id: string; label: string }\n"
        "export function List({ items }: { items: Item[] }) {\n"
        "  return (\n"
        "    <ul>\n"
        "      {items.map((item, idx) => <li key={idx}>{item.label}</li>)}\n"
        "      {items.map((item, idx) => <li key={item.id}>{idx}</li>)}\n"
        "    </ul>\n"
        "  );\n"
        "}\n"
    )
    exit_code, report = run_pristine({"List.tsx": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-21") == [(5, "error")]
