from tests.conftest import RunPristine, rule_findings

CHECK_ID = "DEP-4"
INDEX = (
    'export * from "./delivery";\nexport * from "./types";\nexport * as rendering from "./rendering";\n'
    'export { sendInvoice } from "./sending";\nexport * from "@invoices/core";\n'
)


def test_index_must_not_reexport_a_whole_internal_module(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"invoices/index.ts": INDEX, "invoices/billing.js": INDEX})
    assert rule_findings(report, CHECK_ID) == [(1, "warning"), (2, "warning")]


def test_index_in_tests_is_exempt(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"tests/invoices/index.ts": INDEX})
    assert rule_findings(report, CHECK_ID) == []


def test_python_files_do_not_produce_dep4_findings(run_pristine: RunPristine) -> None:
    _, report = run_pristine(
        {
            "invoices/__init__.py": "from .delivery import send_invoice\n",
            "invoices/billing.py": '__all__ = ["missing"]\n',
        }
    )
    assert rule_findings(report, CHECK_ID) == []
