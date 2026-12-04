from pathlib import Path

import pytest

from pristine.checks.core.placement.module_gravity import CHECK_ID, check_module_gravity
from pristine.reports.findings import Finding, Severity


def _run_gravity(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, files: dict[str, str], checked: list[str] | None = None
) -> list[Finding]:
    monkeypatch.chdir(tmp_path)
    for rel_path, content in files.items():
        full = tmp_path / rel_path
        full.parent.mkdir(parents=True, exist_ok=True)
        full.write_text(content, encoding="utf-8")
    return check_module_gravity(sorted(files) if checked is None else checked)


def test_flags_single_consumer_shared_module_python(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "src/shared/__init__.py": "",
        "src/shared/invoice_math.py": "def total(amount: int) -> int:\n    return amount\n",
        "src/billing/__init__.py": "",
        "src/billing/service.py": "from src.shared.invoice_math import total\ndef run() -> int:\n    return total(5)\n",
    }
    findings = _run_gravity(tmp_path, monkeypatch, files)
    assert len(findings) == 1
    assert findings[0].check_id == CHECK_ID
    assert findings[0].severity == Severity.WARNING
    assert findings[0].path == "src/shared/invoice_math.py"
    assert "in shared folder is only imported by 'src/billing'" in findings[0].message


def test_flags_single_consumer_shared_module_through_ts_barrel(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "src/lib/index.ts": "export { formatTax } from './tax';\n",
        "src/lib/tax.ts": "export const formatTax = (v: number) => String(v);\n",
        "src/orders/checkout.ts": "import { formatTax } from '../lib';\nexport const out = formatTax(1);\n",
    }
    findings = _run_gravity(tmp_path, monkeypatch, files)
    assert len(findings) == 1
    assert findings[0].path == "src/lib/tax.ts"
    assert findings[0].severity == Severity.WARNING
    assert "in shared folder is only imported by 'src/orders'" in findings[0].message


def test_allows_shared_module_used_by_two_features(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "src/shared/money.ts": "export const cents = (n: number) => n * 100;\n",
        "src/billing/charge.ts": "import { cents } from '../shared/money';\nexport const a = cents(1);\n",
        "src/orders/cart.ts": "import { cents } from '../shared/money';\nexport const b = cents(2);\n",
    }
    assert _run_gravity(tmp_path, monkeypatch, files) == []


def test_flags_zero_local_affinity_module_imported_by_single_foreign_dir(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "src/auth/invoice_helper.ts": "export const taxRate = 0.2;\n",
        "src/auth/login.ts": "export const login = () => true;\n",
        "src/billing/checkout.ts": "import { taxRate } from '../auth/invoice_helper';\nexport const rate = taxRate;\n",
    }
    findings = _run_gravity(tmp_path, monkeypatch, files)
    assert len(findings) == 1
    assert findings[0].path == "src/auth/invoice_helper.ts"
    assert findings[0].severity == Severity.WARNING
    assert "never used locally and only imported by 'src/billing'" in findings[0].message


def test_allows_module_with_local_outgoing_affinity(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "src/auth/tokens.ts": "export const sign = () => 'tok';\n",
        "src/auth/session.ts": "import { sign } from './tokens';\nexport const openSession = () => sign();\n",
        "src/billing/checkout.ts": "import { openSession } from '../auth/session';\nexport const s = openSession();\n",
    }
    assert _run_gravity(tmp_path, monkeypatch, files) == []


def test_allows_ancestor_descendant_and_service_dirs(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "pristine.toml": 'service_dirs = ["adapters"]\n',
        "src/billing/helpers/tax.ts": "export const tax = 1;\n",
        "src/billing/service.ts": "import { tax } from './helpers/tax';\nexport const out = tax;\n",
        "src/services/stripe.ts": "export const charge = () => 1;\n",
        "src/adapters/mailer.ts": "export const send = () => 1;\n",
        "src/orders/pay.ts": (
            "import { charge } from '../services/stripe';\n"
            "import { send } from '../adapters/mailer';\n"
            "export const paid = charge() + send();\n"
        ),
    }
    checked = [path for path in sorted(files) if path.endswith(".ts")]
    assert _run_gravity(tmp_path, monkeypatch, files, checked=checked) == []


def test_ignores_tests_cli_entrypoints_and_unchecked_files(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "src/shared/only_tested.ts": "export const x = 1;\n",
        "tests/only_tested.test.ts": "import { x } from '../src/shared/only_tested';\nexport const t = x;\n",
        "src/catalog/guide.ts": "export const guide = 'hi';\n",
        "src/cli/render.ts": "import { guide } from '../catalog/guide';\nexport const out = guide;\n",
        "src/shared/misplaced.ts": "export const y = 2;\n",
        "src/billing/use.ts": "import { y } from '../shared/misplaced';\nexport const z = y;\n",
    }
    checked = [
        "src/shared/only_tested.ts",
        "src/catalog/guide.ts",
        "src/cli/render.ts",
        "src/billing/use.ts",
    ]
    assert _run_gravity(tmp_path, monkeypatch, files, checked=checked) == []
