import json
from pathlib import Path

import pytest

from pristine.checks.definitions import PathCheck
from pristine.cli import main as cli_main
from pristine.cli.architecture.impact import ImpactReport, _exceeds_blast_radius
from pristine.cli.main import main
from pristine.contract.loading import load_contract
from pristine.contract.schema import ContractError
from pristine.reports.findings import Finding
from tests.conftest import RunPristine, parsed_report

LONG_FILE = "".join(f"value_{index} = {index}\n" for index in range(201))


def test_parser_recovery_is_incomplete_verification(run_pristine: RunPristine) -> None:
    exit_code, report = run_pristine({"broken.py": "def broken(:\n    return 1\n"})
    assert exit_code == 3
    assert report["verification_status"] == "incomplete"
    assert report["summary"]["verification_failures"] == 1


def test_incomplete_verification_takes_priority_over_rule_errors(run_pristine: RunPristine) -> None:
    exit_code, report = run_pristine(
        {
            "broken.py": "def broken(:\n",
            "notes.md": "# notes\n",
            "values.py": LONG_FILE,
            "source.unknownlang": "value\n",
        }
    )
    assert exit_code == 3
    assert report["summary"]["errors"] == 1
    assert report["summary"]["verification_failures"] == 1
    assert report["unsupported"] == ["source.unknownlang"]
    assert [entry["path"] for entry in report["skipped"]] == ["notes.md"]
    assert report["missing"] == []


def test_parser_unchecked_reports_incomplete_verification_without_other_outcome_failures(
    run_pristine: RunPristine, capsys: pytest.CaptureFixture[str]
) -> None:
    run_pristine({"broken.py": "def broken(:\n", "notes.md": "# notes\n", "source.unknownlang": "value\n"})
    exit_code = main(["check", ".", "gone.py", "--json"])
    report = parsed_report(capsys.readouterr().out)
    assert exit_code == 3
    assert report["verification_status"] == "incomplete"
    assert report["summary"]["verification_failures"] == 1
    assert report["unsupported"] == ["source.unknownlang"]
    assert [entry["path"] for entry in report["skipped"]] == ["notes.md"]
    assert report["missing"] == ["gone.py"]


def test_path_check_crash_produces_incomplete_verification(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    (tmp_path / "app.py").write_text("value = 1\n", encoding="utf-8")
    monkeypatch.chdir(tmp_path)

    def crashing(_: list[str]) -> list[Finding]:
        raise RuntimeError("boom")

    fake_check = PathCheck(check_id="STR-99", title="Boom", summary="Explodes", run=crashing)
    monkeypatch.setattr(cli_main, "path_checks", lambda: (fake_check,))
    exit_code = main(["check", "app.py", "--json"])
    report = parsed_report(capsys.readouterr().out)
    assert exit_code == 3
    assert report["verification_status"] == "incomplete"
    assert any(f["check_id"] == "STR-99" and f["kind"] == "verification" for f in report["findings"])


def test_invalid_utf8_contract_raises_contract_error(tmp_path: Path) -> None:
    (tmp_path / "pristine.toml").write_bytes(b"\xff\xfe\x00invalid")
    with pytest.raises(ContractError, match="invalid UTF-8"):
        load_contract(tmp_path)


def test_impact_reports_contract_error_and_exact_blast_radius(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    (tmp_path / "pristine.toml").write_text("exclude = 123\n", encoding="utf-8")
    (tmp_path / "app.py").write_text("value = 1\n", encoding="utf-8")
    monkeypatch.chdir(tmp_path)
    assert main(["impact", "app.py", "--json"]) == 2
    payload = json.loads(capsys.readouterr().out)
    assert "error" in payload
    tiny = ImpactReport(("a.py",), ("b.py",), ("b.py",), 10_000, 0.0, (".",), (), global_impact=False)
    assert _exceeds_blast_radius(tiny, 0) is True
    exact = ImpactReport(("a.py",), ("b.py",), ("b.py",), 10, 10.0, (".",), (), global_impact=False)
    assert _exceeds_blast_radius(exact, 10) is False


def test_init_write_exclusive_and_refuses_symlinks(tmp_path: Path, capsys: pytest.CaptureFixture[str]) -> None:
    (tmp_path / "app.py").write_text("value = 1\n", encoding="utf-8")
    target = tmp_path / "pristine.toml"
    target.symlink_to(tmp_path / "nonexistent")
    assert main(["init", str(tmp_path), "--write"]) == 2
    assert "already exists" in capsys.readouterr().err
    assert main(["init", str(tmp_path), "--write", "--force"]) == 2
    assert "symlink" in capsys.readouterr().err
    target.unlink()
    assert main(["init", str(tmp_path), "--write"]) == 0
    assert target.is_file()
    assert main(["init", str(tmp_path), "--write", "--force"]) == 0
