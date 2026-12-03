import json
from pathlib import Path

import pytest

from pristine.cli.main import main
from tests.conftest import json_object, run_git


def _init_repo(directory: Path, files: dict[str, str]) -> None:
    run_git(directory, "init")
    run_git(directory, "config", "user.email", "test@example.com")
    run_git(directory, "config", "user.name", "Test User")
    for name, text in files.items():
        target = directory / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, encoding="utf-8")
    run_git(directory, "add", ".")
    run_git(directory, "commit", "-m", "initial")


def test_changed_works_from_subdirectory(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    _init_repo(tmp_path, {"backend/app.py": "value = 1\n"})
    (tmp_path / "backend" / "app.py").write_text("value = 1\n# noisy comment\n", encoding="utf-8")
    monkeypatch.chdir(tmp_path / "backend")

    assert main(["check", "--changed", "--json"]) == 1
    document = json_object(json.loads(capsys.readouterr().out))
    assert document["verification_status"] == "complete"
    findings = document["findings"]
    assert isinstance(findings, list)
    assert [(json_object(item)["path"], json_object(item)["check_id"]) for item in findings] == [("app.py", "STR-4")]


def test_diff_lines_keeps_file_function_and_test_findings_and_handles_noprefix(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    base_fn = "def long_fn(x: int) -> int:\n" + "    x += 1\n" * 45 + "    return x\n"
    _init_repo(
        tmp_path,
        {
            "grow.py": base_fn,
            "test_one.py": "def test_one():\n    x = 1\n    assert x == 1\n",
        },
    )
    run_git(tmp_path, "config", "diff.noprefix", "true")
    (tmp_path / "grow.py").write_text("def long_fn(x: int) -> int:\n" + "    x += 1\n" * 52 + "    return x\n")
    (tmp_path / "test_one.py").write_text("def test_one():\n    x = 1\n    _ = x\n")
    monkeypatch.chdir(tmp_path)

    assert main(["check", "--changed", "--diff-lines", "--json"]) == 1
    document = json_object(json.loads(capsys.readouterr().out))
    findings = document["findings"]
    assert isinstance(findings, list)
    ids = {json_object(item)["check_id"] for item in findings}
    assert {"STR-2", "TEST-7"} <= ids


def test_str9_crowded_directory_enforced_under_changed_and_diff_lines(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    initial = {f"pkg/mod_{index:02d}.py": f"VALUE_{index} = {index}\n" for index in range(15)}
    _init_repo(tmp_path, initial)
    (tmp_path / "pkg" / "mod_15.py").write_text("VALUE_15 = 15\n", encoding="utf-8")
    monkeypatch.chdir(tmp_path)

    assert main(["check", "--changed", "--diff-lines", "--json"]) == 1
    document = json_object(json.loads(capsys.readouterr().out))
    findings = document["findings"]
    assert isinstance(findings, list)
    assert any(
        json_object(item)["check_id"] == "STR-9" and json_object(item)["path"] == "pkg/mod_15.py" for item in findings
    )
