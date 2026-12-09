from pathlib import Path

import pytest

from pristine.checks.core.placement.init_files import CHECK_ID, MESSAGE, check_init_files
from pristine.contract.loading import load_contract
from pristine.contract.schema import ContractError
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


def test_allows_empty_and_comment_only_init_files(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    assert _run_init_check(tmp_path, monkeypatch, {"pkg/__init__.py": ""}, "pkg/__init__.py") == []
    assert _run_init_check(tmp_path, monkeypatch, {"pkg/__init__.py": "# package marker\n"}, "pkg/__init__.py") == []


def test_flags_every_statement_in_init_file(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    source = (
        '"""Package facade."""\n'
        "from pkg.core import run\n"
        '__all__ = ["run"]\n'
        "DEFAULT_LIMIT = 10\n"
        "def build() -> int:\n"
        "    return 1\n"
    )
    findings = _run_init_check(tmp_path, monkeypatch, {"pkg/__init__.py": source}, "pkg/__init__.py")
    assert [(f.line, f.check_id, f.severity, f.message) for f in findings] == [
        (1, CHECK_ID, Severity.ERROR, MESSAGE),
        (2, CHECK_ID, Severity.ERROR, MESSAGE),
        (3, CHECK_ID, Severity.ERROR, MESSAGE),
        (4, CHECK_ID, Severity.ERROR, MESSAGE),
        (5, CHECK_ID, Severity.ERROR, MESSAGE),
    ]


def test_flags_decorated_control_flow_and_chained_assignments(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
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
    assert all(finding.severity == Severity.ERROR and finding.message == MESSAGE for finding in findings)


def test_empty_init_files_key_is_rejected(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.chdir(tmp_path)
    (tmp_path / "pristine.toml").write_text("empty_init_files = true\n", encoding="utf-8")
    with pytest.raises(ContractError, match="unknown key in pristine contract: empty_init_files"):
        load_contract(tmp_path)


def test_exempts_tests_migrations_and_named_modules(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    code = "def helper() -> int:\n    return 1\n"
    for target in ("tests/pkg/__init__.py", "migrations/__init__.py", "alembic/__init__.py", "pkg/module.py"):
        assert _run_init_check(tmp_path, monkeypatch, {target: code}, target) == []
