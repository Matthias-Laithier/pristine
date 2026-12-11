from pathlib import Path

import pytest

from pristine.checks.core.readability.structural_clones import collection
from pristine.cli.main import main
from pristine.reports.outcomes import Unchecked
from tests.conftest import RunPristine, parsed_report, rule_findings, run_git

CHECK_ID = "STR-22"
INVOICE_FN = """export function settleInvoice(invoice) {
  let total = 0;
  for (const line of invoice.lines) {
    if (line.refunded) {
      continue;
    }
    total += line.amount;
  }
  invoice.total = total;
  return total;
}
"""
ORDER_ARROW = """export const settleOrder = (order) => {
  let subtotal = 0;
  for (const item of order.lines) {
    if (item.refunded) {
      continue;
    }
    subtotal += item.amount;
  }
  order.total = subtotal;
  return subtotal;
};
"""


READ_ONE = """export async function readOne(filePath: string): Promise<string | null> {
  try {
    const trimmed = (await readFile(filePath, "utf-8")).trim();
    const payload = { trimmed };
    return payload.trimmed.length > 0 ? payload.trimmed : null;
  } catch (error) {
    if (isMissing(error)) {
      return null;
    }
    throw error;
  }
}
"""
READ_TWO = """export async function readTwo(targetPath: string): Promise<string | null> {
  try {
    const cleaned = (await readFile(targetPath, "utf-8")).trim();
    const result = { trimmed: cleaned };
    return result.trimmed.length > 0 ? result.trimmed : null;
  } catch (err) {
    if (isMissing(err)) {
      return null;
    }
    throw err;
  }
}
"""


@pytest.mark.parametrize("suffix", ["js", "ts", "tsx", "mjs", "mts"])
def test_script_structural_clones_detect_renamed_bindings_with_witness(run_pristine: RunPristine, suffix: str) -> None:
    _, report = run_pristine({f"invoice.{suffix}": INVOICE_FN, f"orders.{suffix}": ORDER_ARROW})
    assert rule_findings(report, "STR-10") == []
    assert rule_findings(report, CHECK_ID) == [(1, "warning")]
    finding = next(item for item in report["findings"] if item["check_id"] == CHECK_ID)
    assert finding["path"] == f"invoice.{suffix}"
    assert f"settleOrder at orders.{suffix}:1" in finding["message"]
    assert "renamed: total->subtotal, line->item, invoice->order" in finding["message"]


def test_script_catch_clause_and_shorthand_property_equivalence(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"a.ts": READ_ONE, "b.ts": READ_TWO})
    assert rule_findings(report, CHECK_ID) == [(1, "warning")]
    finding = next(item for item in report["findings"] if item["check_id"] == CHECK_ID)
    assert "error->err" in finding["message"]
    assert "filePath->targetPath" in finding["message"]


@pytest.mark.parametrize(
    ("first", "second"),
    [
        (INVOICE_FN, INVOICE_FN.replace("settleInvoice", "settleAgain")),
        (
            "export function sub(a: number, b: number) { if (a < 0) { return 0; } const d = a - b; log(d); save(d); return d; }\n",
            "export function rsub(a: number, b: number) { if (b < 0) { return 0; } const d = b - a; log(d); save(d); return d; }\n",
        ),
        (
            "export function a(payload: any) { const { userId } = payload; if (!userId) { return null; } log(userId); save(userId); return { userId }; }\n",
            "export function b(input: any) { const { orderId } = input; if (!orderId) { return null; } log(orderId); save(orderId); return { orderId }; }\n",
        ),
        (
            "export function a({ userId }: any) { if (!userId) { return null; } const id = clean(userId); log(id); save(id); return id; }\n",
            "export function b({ orderId }: any) { if (!orderId) { return null; } const id = clean(orderId); log(id); save(id); return id; }\n",
        ),
        (
            "export function a(raw: string) { if (!raw) { return null; } const data = parse(raw) as User; log(data); save(data); return data; }\n",
            "export function b(text: string) { if (!text) { return null; } const item = parse(text) as Order; log(item); save(item); return item; }\n",
        ),
        (
            "export function ViewA(a: string) { if (!a) { return null; } const label = clean(a); log(label); save(label); return <a>{label}</a>; }\n",
            "export function ViewB(b: string) { if (!b) { return null; } const label = clean(b); log(label); save(label); return <b>{label}</b>; }\n",
        ),
        (INVOICE_FN.replace("export function", "export async function"), ORDER_ARROW),
    ],
    ids=[
        "exact-handled-by-str10",
        "swapped-params",
        "shorthand-different-keys",
        "destructured-param-keys",
        "different-as-type",
        "different-jsx-tag",
        "async-vs-sync",
    ],
)
def test_script_structural_precision_invariants(run_pristine: RunPristine, first: str, second: str) -> None:
    _, report = run_pristine({"a.tsx": first, "b.tsx": second})
    assert rule_findings(report, CHECK_ID) == []


@pytest.mark.parametrize(
    "path", ["tests/orders.ts", "orders.test.ts", "generated/orders.ts", "vendor/orders.ts", "templates/orders.ts"]
)
def test_script_structural_path_exemptions(run_pristine: RunPristine, path: str) -> None:
    _, report = run_pristine({"invoice.ts": INVOICE_FN, path: ORDER_ARROW})
    assert rule_findings(report, CHECK_ID) == []


def test_script_structural_single_file_comparison_and_worker_failure(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
    run_pristine: RunPristine,
) -> None:
    run_git(tmp_path, "init", "--quiet")
    monkeypatch.chdir(tmp_path)
    Path("invoice.ts").write_text(INVOICE_FN)
    Path("orders.ts").write_text(ORDER_ARROW)
    main(["check", "orders.ts", "--only", CHECK_ID, "--json"])
    report = parsed_report(capsys.readouterr().out)
    assert rule_findings(report, CHECK_ID) == [(1, "warning")]
    finding = next(item for item in report["findings"] if item["check_id"] == CHECK_ID)
    assert finding["path"] == "orders.ts"

    def failed_workers(paths: list[str], _jobs: int, _command: tuple[str, ...]) -> dict[str, Unchecked]:
        return {path: Unchecked("worker failed") for path in paths}

    monkeypatch.setattr(collection, "inspect_in_workers", failed_workers)
    _, fail_report = run_pristine({"invoice.ts": INVOICE_FN})
    verification = next(item for item in fail_report["findings"] if item["check_id"] == CHECK_ID)
    assert verification["kind"] == "verification"
    assert verification["message"] == "worker failed"
