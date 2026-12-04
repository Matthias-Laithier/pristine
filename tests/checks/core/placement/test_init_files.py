from pathlib import Path

import pytest

from pristine.checks.core.placement.init_files import (
    CHECK_ID,
    CODE_MESSAGE,
    EMPTY_MESSAGE,
    check_init_files,
)
from pristine.contract import ContractError, load_contract
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import parse_file


def _run_init_check(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    files: dict[str, str],
    target: str,
) -> list[Finding]:
    monkeypatch.chdir(tmp_path)
    for rel_path, content in files.items():
        full = tmp_path / rel_path
        full.parent.mkdir(parents=True, exist_ok=True)
        full.write_text(content, encoding="utf-8")
    parsed = parse_file(target, files[target], "python")
    return check_init_files(parsed)


def test_allows_empty_and_pure_reexport_init_files(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    facade = (
        '"""Package facade."""\n'
        "from __future__ import annotations\n"
        "import os\n"
        "from pkg.service import run\n"
        "lazy from pkg.extra import helper\n"
        '__version__ = "1.0.0"\n'
        '__all__ = ["helper", "run"]\n'
    )
    assert _run_init_check(tmp_path, monkeypatch, {"pkg/__init__.py": ""}, "pkg/__init__.py") == []
    assert _run_init_check(tmp_path, monkeypatch, {"pkg/__init__.py": facade}, "pkg/__init__.py") == []


def test_flags_implementation_code_in_init_file(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    source = (
        "from pkg.core import run\n"
        "DEFAULT_LIMIT = 10\n"
        "def build() -> int:\n"
        "    return 1\n"
        "class Service:\n"
        "    pass\n"
        "if DEFAULT_LIMIT:\n"
        "    run()\n"
        "run()\n"
    )
    findings = _run_init_check(tmp_path, monkeypatch, {"pkg/__init__.py": source}, "pkg/__init__.py")
    assert [(f.line, f.check_id, f.severity, f.message) for f in findings] == [
        (2, CHECK_ID, Severity.ERROR, CODE_MESSAGE),
        (3, CHECK_ID, Severity.ERROR, CODE_MESSAGE),
        (5, CHECK_ID, Severity.ERROR, CODE_MESSAGE),
        (7, CHECK_ID, Severity.ERROR, CODE_MESSAGE),
        (9, CHECK_ID, Severity.ERROR, CODE_MESSAGE),
    ]


def test_flags_decorated_control_flow_and_chained_version_assignments(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    source = (
        "@decorator\n"
        "def handler() -> None:\n"
        "    pass\n"
        "for item in (1, 2):\n"
        "    pass\n"
        "try:\n"
        "    pass\n"
        "except ValueError:\n"
        "    pass\n"
        '__version__ = leaked = "1.0"\n'
    )
    findings = _run_init_check(tmp_path, monkeypatch, {"pkg/__init__.py": source}, "pkg/__init__.py")
    assert [finding.line for finding in findings] == [1, 4, 6, 10]
    assert all(finding.severity == Severity.ERROR and finding.message == CODE_MESSAGE for finding in findings)


def test_empty_init_files_contract_flags_reexports_and_allows_empty(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "pristine.toml": "empty_init_files = true\n",
        "pkg/__init__.py": '"""Doc."""\nfrom pkg.core import run\n__all__ = ["run"]\n',
        "empty_pkg/__init__.py": "",
    }
    findings = _run_init_check(tmp_path, monkeypatch, files, "pkg/__init__.py")
    assert [(f.line, f.severity, f.message) for f in findings] == [
        (1, Severity.ERROR, EMPTY_MESSAGE),
        (2, Severity.ERROR, EMPTY_MESSAGE),
        (3, Severity.ERROR, EMPTY_MESSAGE),
    ]
    assert _run_init_check(tmp_path, monkeypatch, files, "empty_pkg/__init__.py") == []


def test_contract_rejects_non_boolean_empty_init_files(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.chdir(tmp_path)
    (tmp_path / "pristine.toml").write_text('empty_init_files = "yes"\n', encoding="utf-8")
    with pytest.raises(ContractError, match="empty_init_files must be a boolean"):
        load_contract(tmp_path)


def test_exempts_tests_migrations_and_named_modules(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    code = "def helper() -> int:\n    return 1\n"
    for target in ("tests/pkg/__init__.py", "migrations/__init__.py", "alembic/__init__.py", "pkg/module.py"):
        assert _run_init_check(tmp_path, monkeypatch, {target: code}, target) == []


def test_allows_concatenated_parenthesized_docstrings_and_rejects_dynamic_docstrings_and_metadata(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    valid = '(\n    "Package "\n    "facade."\n)\n__version__ = (1, 0, 0)\n__all__ = ("run",)\n'
    assert _run_init_check(tmp_path, monkeypatch, {"pkg/__init__.py": valid}, "pkg/__init__.py") == []

    invalid = 'f"{init()}"\n__version__ = open("VERSION").read()\n__all__ = list(exports)\n'
    findings = _run_init_check(tmp_path, monkeypatch, {"pkg/__init__.py": invalid}, "pkg/__init__.py")
    assert [finding.line for finding in findings] == [1, 2, 3]
