from pathlib import Path
from textwrap import indent

import pytest

from pristine.cli.main import main
from tests.conftest import JsonReport, RunPristine, parsed_report, rule_findings, run_git

CHECK_ID = "STR-22"
SETTLE_INVOICE = """    total = 0
    for line in invoice.lines:
        if line.refunded:
            continue
        total += line.amount
    invoice.total = total
    return total
"""
SETTLE_ORDER = """    subtotal = 0
    for item in order.lines:
        if item.refunded:
            continue
        subtotal += item.amount
    order.total = subtotal
    return subtotal
"""
SHORT_BRANCH = """    if item.open:
        item.close()
        item.notify()
    return item.id
"""
FLAT_SEVEN = """    a = item.a
    b = item.b
    c = item.c
    d = item.d
    e = item.e
    f = item.f
    return a + b + c + d + e + f
"""
FLAT_EIGHT = FLAT_SEVEN.replace("    return ", "    g = item.g\n    return ")


def module(name: str, param: str, body: str, header: str = "") -> str:
    return f'{header}def {name}({param}):\n    """Docstring."""\n{body}'


def reported(report: JsonReport) -> list[tuple[str, int, str]]:
    return [
        (finding["path"], finding["line"], finding["message"])
        for finding in report["findings"]
        if finding["check_id"] == CHECK_ID and finding["severity"] == "warning"
    ]


def test_structural_clone_reports_once_with_renamed_witness_and_skips_exact_clones(run_pristine: RunPristine) -> None:
    _, report = run_pristine(
        {
            "billing/invoices.py": module("settle_invoice", "invoice", SETTLE_INVOICE),
            "billing/exact_copy.py": module("settle_invoice_copy", "invoice", SETTLE_INVOICE),
            "billing/orders.py": f"import json\n\n\n{module('settle_order', 'order', SETTLE_ORDER)}",
        }
    )
    assert rule_findings(report, "STR-10") == [(1, "warning")]
    found = reported(report)
    assert len(found) == 1
    path, line, message = found[0]
    assert (path, line) == ("billing/exact_copy.py", 1)
    assert "settle_order at billing/orders.py:4" in message
    assert "renamed: total->subtotal, line->item, invoice->order" in message
    assert "billing/invoices.py" not in message


def test_exact_only_clones_are_not_double_reported_by_structural_check(run_pristine: RunPristine) -> None:
    _, report = run_pristine(
        {
            "a.py": module("settle_a", "invoice", SETTLE_INVOICE),
            "b.py": module("settle_b", "invoice", SETTLE_INVOICE),
        }
    )
    assert rule_findings(report, "STR-10") == [(1, "warning")]
    assert reported(report) == []


def test_structural_clone_detects_nested_scopes_and_flat_eight_statement_bodies(run_pristine: RunPristine) -> None:
    _, report = run_pristine(
        {
            "a.py": module("build_a", "item", FLAT_EIGHT),
            "b.py": module(
                "build_b", "row", FLAT_EIGHT.replace("item", "row").replace("a =", "x =").replace("a +", "x +")
            ),
        }
    )
    assert len(reported(report)) == 1
    assert "renamed: a->x, item->row" in reported(report)[0][2]


@pytest.mark.parametrize(
    "files",
    [
        {"a.py": module("f", "item", SHORT_BRANCH), "b.py": module("g", "row", SHORT_BRANCH.replace("item", "row"))},
        {"a.py": module("f", "item", FLAT_SEVEN), "b.py": module("g", "row", FLAT_SEVEN.replace("item", "row"))},
        {
            "a.py": "def sub(a, b):\n    if a < 0:\n        return 0\n    diff = a - b\n    log(diff)\n    save(diff)\n    return diff\n",
            "b.py": "def rsub(a, b):\n    if b < 0:\n        return 0\n    diff = b - a\n    log(diff)\n    save(diff)\n    return diff\n",
        },
        {
            "a.py": module("f", "invoice", SETTLE_INVOICE),
            "b.py": module("g", "order", SETTLE_ORDER.replace(".lines", ".entries")),
        },
        {
            "a.py": "def f(raw):\n    import json\n    if not raw:\n        return None\n    parsed = json.loads(raw)\n    log(parsed)\n    save(parsed)\n    return parsed\n",
            "b.py": "def g(text):\n    import yaml\n    if not text:\n        return None\n    data = yaml.loads(text)\n    log(data)\n    save(data)\n    return data\n",
        },
        {
            "a.py": "def f(x):\n    global count_a\n    if x:\n        count_a += 1\n    log(count_a)\n    save(count_a)\n    return count_a\n",
            "b.py": "def g(y):\n    global count_b\n    if y:\n        count_b += 1\n    log(count_b)\n    save(count_b)\n    return count_b\n",
        },
        {
            "a.py": "async " + module("f", "invoice", SETTLE_INVOICE),
            "b.py": module("g", "order", SETTLE_ORDER),
        },
        {
            "a.py": module("f", "invoice", SETTLE_INVOICE),
            "tests/test_orders.py": module("g", "order", SETTLE_ORDER),
        },
        {
            "a.py": module("f", "invoice", SETTLE_INVOICE),
            "migrations/0002.py": module("g", "order", SETTLE_ORDER),
        },
        {
            "a.py": module("f", "invoice", SETTLE_INVOICE),
            "orders.py": module("g", "order", SETTLE_ORDER, "# @generated\n"),
        },
        {
            "a.py": module("f", "invoice", SETTLE_INVOICE, "@overload\n"),
            "b.py": module("g", "order", SETTLE_ORDER, "@typing.overload\n"),
        },
        {
            "a.py": f"class A(Protocol):\n{indent(module('f', 'invoice', SETTLE_INVOICE), '    ')}",
            "b.py": f"class B(Protocol):\n{indent(module('g', 'order', SETTLE_ORDER), '    ')}",
        },
    ],
    ids=[
        "short-branch",
        "flat-seven",
        "swapped-params",
        "different-attr",
        "local-import",
        "global-name",
        "async-vs-sync",
        "test-file",
        "migration",
        "generated",
        "overload",
        "protocol",
    ],
)
def test_precision_invariants_and_exemptions_prevent_false_positives(
    run_pristine: RunPristine, files: dict[str, str]
) -> None:
    _, report = run_pristine(files)
    assert reported(report) == []


def test_single_file_check_compares_repository_and_honors_isolated_contract(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    run_git(tmp_path, "init", "--quiet")
    (tmp_path / "pristine.toml").write_text('isolated = ["features/*"]\n')
    (tmp_path / "features/billing").mkdir(parents=True)
    (tmp_path / "features/shipping").mkdir(parents=True)
    (tmp_path / "features/billing/invoices.py").write_text(module("settle_invoice", "invoice", SETTLE_INVOICE))
    (tmp_path / "features/shipping/orders.py").write_text(module("settle_order", "order", SETTLE_ORDER))
    monkeypatch.chdir(tmp_path)
    main(["check", "features/shipping/orders.py", "--only", "STR-22", "--json"])
    found = reported(parsed_report(capsys.readouterr().out))
    assert len(found) == 1
    assert found[0][0] == "features/shipping/orders.py"
    assert "lower shared module" in found[0][2]
    assert "settle_invoice at features/billing/invoices.py:1" in found[0][2]
