from pathlib import Path

import pytest

from pristine.checks.core.placement.module_cohesion import CHECK_ID, check_module_cohesion
from pristine.reports.findings import Finding, Severity


def _run_cohesion(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, files: dict[str, str], checked: list[str] | None = None
) -> list[Finding]:
    tmp_path.mkdir(parents=True, exist_ok=True)
    monkeypatch.chdir(tmp_path)
    for rel_path, content in files.items():
        full = tmp_path / rel_path
        full.parent.mkdir(parents=True, exist_ok=True)
        full.write_text(content, encoding="utf-8")
    return check_module_cohesion(sorted(files) if checked is None else checked)


def test_flags_python_module_with_two_disjoint_symbol_groups_as_warning(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "src/__init__.py": "",
        "src/shared/__init__.py": "",
        "src/shared/mixed.py": (
            "def sign_token(user: str) -> str:\n    return f'tok:{user}'\n"
            "def verify_token(tok: str) -> bool:\n    return tok == sign_token('a')\n"
            "def calc_tax(amount: int) -> int:\n    return amount // 10\n"
            "def calc_total(amount: int) -> int:\n    return amount + calc_tax(amount)\n"
        ),
        "src/auth/__init__.py": "",
        "src/auth/login.py": "from src.shared.mixed import sign_token, verify_token\nOK = verify_token(sign_token('a'))\n",
        "src/billing/__init__.py": "",
        "src/billing/invoice.py": "from src.shared.mixed import calc_total\nCHARGE = calc_total(10)\n",
    }
    findings = _run_cohesion(tmp_path, monkeypatch, files)
    expected = (
        "module 'src/shared/mixed.py' holds 2 unrelated symbol groups used by disjoint directories; "
        "split into focused modules"
    )
    assert [(f.path, f.check_id, f.severity, f.message) for f in findings] == [
        ("src/shared/mixed.py", CHECK_ID, Severity.WARNING, expected)
    ]


def test_flags_python_module_with_three_disjoint_groups_as_error(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "src/__init__.py": "",
        "src/shared/__init__.py": "",
        "src/shared/kitchen_sink.py": (
            "def a1() -> int:\n    return 1\n"
            "def a2() -> int:\n    return a1()\n"
            "def b1() -> int:\n    return 2\n"
            "def b2() -> int:\n    return b1()\n"
            "def c1() -> int:\n    return 3\n"
            "def c2() -> int:\n    return c1()\n"
        ),
        "src/alpha/__init__.py": "",
        "src/alpha/use.py": "from src.shared.kitchen_sink import a2\nX = a2()\n",
        "src/beta/__init__.py": "",
        "src/beta/use.py": "from src.shared.kitchen_sink import b2\nY = b2()\n",
        "src/gamma/__init__.py": "",
        "src/gamma/use.py": "from src.shared.kitchen_sink import c2\nZ = c2()\n",
    }
    findings = _run_cohesion(tmp_path, monkeypatch, files)
    assert len(findings) == 1
    assert findings[0].severity == Severity.ERROR
    assert "holds 3 unrelated symbol groups" in findings[0].message


def test_flags_typescript_mixed_concern_module(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "src/shared/mixed.ts": (
            "export interface AuthToken { value: string; }\n"
            "export function makeToken(value: string): AuthToken { return { value }; }\n"
            "export const taxRate = 0.2;\n"
            "export function withTax(amount: number): number { return amount * (1 + taxRate); }\n"
        ),
        "src/auth/login.ts": "import { makeToken } from '../shared/mixed';\nexport const t = makeToken('x');\n",
        "src/billing/pay.ts": "import { withTax } from '../shared/mixed';\nexport const p = withTax(10);\n",
    }
    findings = _run_cohesion(tmp_path, monkeypatch, files)
    assert len(findings) == 1
    assert findings[0].path == "src/shared/mixed.ts"
    assert findings[0].severity == Severity.WARNING


def test_allows_shared_private_helper_coimport_and_namespace_import(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    shared_helper = {
        "src/__init__.py": "",
        "src/shared/__init__.py": "",
        "src/shared/coupled.py": (
            "def _norm(v: str) -> str:\n    return v.strip()\n"
            "def a1(v: str) -> str:\n    return _norm(v)\n"
            "def a2(v: str) -> str:\n    return a1(v)\n"
            "def b1(v: str) -> str:\n    return _norm(v)\n"
            "def b2(v: str) -> str:\n    return b1(v)\n"
        ),
        "src/auth/__init__.py": "",
        "src/auth/use.py": "from src.shared.coupled import a2\nX = a2('x')\n",
        "src/billing/__init__.py": "",
        "src/billing/use.py": "from src.shared.coupled import b2\nY = b2('y')\n",
    }
    assert _run_cohesion(tmp_path, monkeypatch, shared_helper) == []

    coimported = {
        "src/shared/co.ts": (
            "export const a1 = 1;\nexport const a2 = () => a1;\nexport const b1 = 2;\nexport const b2 = () => b1;\n"
        ),
        "src/auth/use.ts": "import { a2 } from '../shared/co';\nexport const x = a2();\n",
        "src/billing/use.ts": "import { b2 } from '../shared/co';\nexport const y = b2();\n",
        "src/orders/both.ts": "import * as co from '../shared/co';\nexport const z = co.a2() + co.b2();\n",
    }
    assert _run_cohesion(tmp_path, monkeypatch, coimported) == []


def test_allows_overlapping_consumer_directories_and_small_modules(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "src/shared/overlap.ts": (
            "export const a1 = 1;\nexport const a2 = () => a1;\nexport const b1 = 2;\nexport const b2 = () => b1;\n"
        ),
        "src/orders/first.ts": "import { a2 } from '../shared/overlap';\nexport const x = a2();\n",
        "src/orders/second.ts": "import { b2 } from '../shared/overlap';\nexport const y = b2();\n",
        "src/shared/small.ts": "export const s1 = 1;\nexport const s2 = 2;\nexport const s3 = 3;\n",
        "src/alpha/u.ts": "import { s1 } from '../shared/small';\nexport const a = s1;\n",
        "src/beta/u.ts": "import { s2 } from '../shared/small';\nexport const b = s2;\n",
    }
    assert _run_cohesion(tmp_path, monkeypatch, files) == []


def test_test_coimport_does_not_mask_production_split(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "src/__init__.py": "",
        "src/shared/__init__.py": "",
        "src/shared/mixed.py": (
            "def a1() -> int:\n    return 1\n"
            "def a2() -> int:\n    return a1()\n"
            "def b1() -> int:\n    return 2\n"
            "def b2() -> int:\n    return b1()\n"
        ),
        "src/auth/__init__.py": "",
        "src/auth/use.py": "from src.shared.mixed import a2\nX = a2()\n",
        "src/billing/__init__.py": "",
        "src/billing/use.py": "from src.shared.mixed import b2\nY = b2()\n",
        "tests/test_mixed.py": "from src.shared.mixed import a2, b2\nassert a2() + b2() == 3\n",
    }
    findings = _run_cohesion(tmp_path / "t1", monkeypatch, files)
    assert [f.path for f in findings] == ["src/shared/mixed.py"]


def test_template_interpolations_link_typescript_symbols(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "src/shared/fmt.ts": (
            "const PREFIX = 'p';\n"
            "export const a1 = () => `${PREFIX}:1`;\n"
            "export const a2 = () => a1();\n"
            "export const b1 = () => `${PREFIX}:2`;\n"
            "export const b2 = () => b1();\n"
        ),
        "src/alpha/u.ts": "import { a2 } from '../shared/fmt';\nexport const x = a2();\n",
        "src/beta/u.ts": "import { b2 } from '../shared/fmt';\nexport const y = b2();\n",
    }
    assert _run_cohesion(tmp_path / "t2", monkeypatch, files) == []
