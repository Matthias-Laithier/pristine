from pathlib import Path

import pytest

from pristine.checks.composition.architecture.facade_boundaries import CHECK_ID, check_facade_boundaries
from pristine.reports.findings import Finding, Severity


def _write_and_check_facades(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, files: dict[str, str], subset: list[str] | None = None
) -> list[Finding]:
    monkeypatch.chdir(tmp_path)
    for rel_path, content in files.items():
        target = tmp_path / rel_path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
    paths = sorted(files) if subset is None else subset
    return check_facade_boundaries(paths)


def test_flags_ts_facade_bypass_and_allows_facade_and_internal_imports(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "src/billing/index.ts": "export { charge } from './service';\n",
        "src/billing/service.ts": "import { tax } from './tax';\nexport const charge = () => tax;\n",
        "src/billing/tax.ts": "export const tax = 1;\n",
        "src/orders/good.ts": "import { charge } from '../billing';\nexport const ok = charge();\n",
        "src/orders/bad.ts": "import { tax } from '../billing/tax';\nexport const bad = tax;\n",
    }
    findings = _write_and_check_facades(tmp_path, monkeypatch, files)
    assert len(findings) == 1
    assert findings[0].check_id == CHECK_ID
    assert findings[0].severity == Severity.ERROR
    assert findings[0].path == "src/orders/bad.ts"
    assert findings[0].line == 1
    assert "bypasses facade 'src/billing/index.ts'" in findings[0].message
    assert "'src/billing/tax.ts'" in findings[0].message


def test_flags_python_subpackage_facade_bypass_and_allows_exported_submodules(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "pkg/__init__.py": "",
        "pkg/billing/__init__.py": (
            "from pkg.billing import public_mod\n"
            "from pkg.billing.service import charge\n"
            "__all__ = ['charge', 'public_mod']\n"
        ),
        "pkg/billing/public_mod.py": "VALUE = 1\n",
        "pkg/billing/service.py": "from pkg.billing.tax import rate\ndef charge() -> int:\n    return rate\n",
        "pkg/billing/tax.py": "rate = 2\n",
        "pkg/orders/good.py": (
            "from pkg.billing import charge, public_mod\ndef ok() -> int:\n    return charge() + public_mod.VALUE\n"
        ),
        "pkg/orders/bad.py": "from pkg.billing.tax import rate\ndef bad() -> int:\n    return rate\n",
    }
    findings = _write_and_check_facades(tmp_path, monkeypatch, files)
    assert len(findings) == 1
    assert findings[0].path == "pkg/orders/bad.py"
    assert findings[0].severity == Severity.ERROR
    assert "bypasses facade 'pkg/billing/__init__.py'" in findings[0].message


def test_ignores_root_index_and_top_level_python_package_init(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "src/index.ts": "export { item } from './item';\n",
        "src/item.ts": "export const item = 1;\n",
        "src/orders/use.ts": "import { item } from '../item';\nexport const out = item;\n",
        "pkg/__init__.py": "from pkg.a import one\n__all__ = ['one']\n",
        "pkg/a.py": "one = 1\n",
        "other/b.py": "from pkg.a import one\ntwo = one\n",
    }
    assert _write_and_check_facades(tmp_path, monkeypatch, files) == []


def test_flags_cross_directory_private_underscore_imports_and_deduplicates_line(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "pkg/__init__.py": "",
        "pkg/billing/__init__.py": "",
        "pkg/billing/_secret.py": "A = 1\nB = 2\n",
        "pkg/billing/service.py": "from pkg.billing._secret import A\nX = A\n",
        "pkg/billing/sub/__init__.py": "",
        "pkg/billing/sub/worker.py": "from pkg.billing._secret import B\nY = B\n",
        "pkg/orders/__init__.py": "",
        "pkg/orders/checkout.py": "from pkg.billing._secret import A, B\nZ = A + B\n",
    }
    findings = _write_and_check_facades(tmp_path, monkeypatch, files)
    assert len(findings) == 1
    assert findings[0].path == "pkg/orders/checkout.py"
    assert findings[0].line == 1
    assert findings[0].severity == Severity.ERROR
    assert "imports private internal module 'pkg/billing/_secret.py'" in findings[0].message


def test_flags_internal_folder_imports_across_boundaries_but_allows_owner_and_tests(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "src/billing/internal/calc.ts": "export const calc = 1;\n",
        "src/billing/service.ts": "import { calc } from './internal/calc';\nexport const run = calc;\n",
        "src/orders/bad.ts": "import { calc } from '../billing/internal/calc';\nexport const bad = calc;\n",
        "src/internal/root_secret.ts": "export const secret = 2;\n",
        "src/app_feature/bad_root.ts": "import { secret } from '../internal/root_secret';\nexport const s = secret;\n",
        "tests/billing.test.ts": "import { calc } from '../src/billing/internal/calc';\nexport const t = calc;\n",
    }
    findings = _write_and_check_facades(tmp_path, monkeypatch, files)
    assert [(finding.path, finding.severity) for finding in findings] == [
        ("src/app_feature/bad_root.ts", Severity.ERROR),
        ("src/orders/bad.ts", Severity.ERROR),
    ]


def test_allows_tanstack_router_root_route_import(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "src/routes/__root.tsx": "export const Route = {};\n",
        "src/router.tsx": "import { Route } from './routes/__root';\nexport const root = Route;\n",
    }
    assert _write_and_check_facades(tmp_path, monkeypatch, files) == []


def test_keys_python_and_script_facades_independently_in_same_directory(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "pkg/__init__.py": "",
        "pkg/billing/__init__.py": "from pkg.billing.service import charge\n__all__ = ['charge']\n",
        "pkg/billing/service.py": "def charge() -> int:\n    return 1\n",
        "pkg/billing/secret_py.py": "VAL = 2\n",
        "pkg/billing/index.ts": "export { pay } from './pay';\n",
        "pkg/billing/pay.ts": "export const pay = 1;\n",
        "pkg/billing/secret_ts.ts": "export const s = 2;\n",
        "pkg/orders/bad.py": "from pkg.billing.secret_py import VAL\nX = VAL\n",
        "pkg/orders/bad.ts": "import { s } from '../billing/secret_ts';\nexport const y = s;\n",
    }
    findings = _write_and_check_facades(tmp_path, monkeypatch, files)
    assert [(f.path, f.severity) for f in findings] == [
        ("pkg/orders/bad.py", Severity.ERROR),
        ("pkg/orders/bad.ts", Severity.ERROR),
    ]
