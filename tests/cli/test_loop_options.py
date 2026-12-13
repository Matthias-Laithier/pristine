import json
from pathlib import Path

import pytest

from pristine.cli.main import main
from tests.conftest import RunPristine, json_object, run_git


def init_repo(directory: Path, files: dict[str, str]) -> None:
    run_git(directory, "init", "-b", "main")
    run_git(directory, "config", "user.name", "Test")
    run_git(directory, "config", "user.email", "test@example.com")
    for name, content in files.items():
        path = directory / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")
    run_git(directory, "add", ".")
    run_git(directory, "commit", "-m", "initial")


def test_changed_checks_only_modified_and_untracked_files(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    init_repo(tmp_path, {"legacy.py": "# pre-existing comment\nvalue = 1\n", "clean.py": "value = 2\n"})
    (tmp_path / "clean.py").write_text("value = 3\n", encoding="utf-8")
    (tmp_path / "fresh.py").write_text("# new comment\nvalue = 4\n", encoding="utf-8")

    assert main(["check", "--changed", "--json"]) == 1
    document = json_object(json.loads(capsys.readouterr().out))
    findings = document["findings"]
    assert isinstance(findings, list)
    assert [json_object(entry)["path"] for entry in findings] == ["fresh.py"]
    assert json_object(document["summary"])["checked_files"] == 2


def test_diff_checks_branch_changes_against_base_ref(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    init_repo(tmp_path, {"legacy.py": "# old comment\nvalue = 1\n", "app.py": "value = 1\n"})
    run_git(tmp_path, "checkout", "-b", "feature")
    (tmp_path / "app.py").write_text("# added on branch\nvalue = 2\n", encoding="utf-8")
    run_git(tmp_path, "add", "app.py")
    run_git(tmp_path, "commit", "-m", "branch edit")

    assert main(["check", "--diff", "main", "--json"]) == 1
    document = json_object(json.loads(capsys.readouterr().out))
    findings = document["findings"]
    assert isinstance(findings, list)
    assert [json_object(entry)["path"] for entry in findings] == ["app.py"]


def test_changed_and_diff_failures_report_incomplete_verification(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    (tmp_path / "app.py").write_text("value = 1\n", encoding="utf-8")

    assert main(["check", "--changed", "--json"]) == 3
    document = json_object(json.loads(capsys.readouterr().out))
    assert document["verification_status"] == "incomplete"

    init_repo(tmp_path, {"app.py": "value = 1\n"})
    assert main(["check", "--diff", "no-such-ref", "--json"]) == 3
    document = json_object(json.loads(capsys.readouterr().out))
    assert document["verification_status"] == "incomplete"


def test_check_requires_paths_when_not_using_changed_or_diff(capsys: pytest.CaptureFixture[str]) -> None:
    assert main(["check"]) == 2
    assert "provide at least one path" in capsys.readouterr().err


def test_only_filters_findings_and_rejects_unknown_selectors(
    run_pristine: RunPristine, capsys: pytest.CaptureFixture[str]
) -> None:
    source = "# a comment\nvalue: object = 1\n" + "".join(f"v_{index} = {index}\n" for index in range(205))
    exit_code, report = run_pristine({"long.py": source}, "--only", "STR-1")
    assert exit_code == 1
    assert report["summary"]["by_check"] == {"STR-1": 1}

    exit_code, report = run_pristine({"long.py": source}, "--only", "SAFE")
    assert exit_code == 0
    assert report["findings"] == []

    assert main(["check", "long.py", "--only", "NOPE-99"]) == 2
    assert "unknown check selector" in capsys.readouterr().err


def test_fail_on_warning_exits_one_on_warning_only_reports(run_pristine: RunPristine) -> None:
    source = "def calculate_invoice():\n" + "    value = 1\n" * 30
    exit_code, report = run_pristine({"values.py": source}, "--fail-on-warning")
    assert report["summary"]["warnings"] == 1
    assert exit_code == 1


def test_context_shows_offending_source_line_in_text_and_json(
    run_pristine: RunPristine, capsys: pytest.CaptureFixture[str]
) -> None:
    run_pristine({"sample.py": "value = 1\n# noisy comment\n"})
    assert main(["check", "sample.py", "--context"]) == 1
    text = capsys.readouterr().out
    assert "      | # noisy comment\n" in text

    assert main(["check", "sample.py", "--context", "--json"]) == 1
    document = json_object(json.loads(capsys.readouterr().out))
    findings = document["findings"]
    assert isinstance(findings, list)
    assert json_object(findings[0])["snippet"] == "# noisy comment"


def test_checks_command_supports_id_and_group_filters(capsys: pytest.CaptureFixture[str]) -> None:
    assert main(["checks", "STR-1", "--json"]) == 0
    entries = json.loads(capsys.readouterr().out)
    assert [entry["check_id"] for entry in entries] == ["STR-1"]

    assert main(["checks", "TEST", "--json"]) == 0
    entries = json.loads(capsys.readouterr().out)
    assert entries and all(entry["check_id"].startswith("TEST-") for entry in entries)

    assert main(["checks", "UNKNOWN"]) == 2
    assert "unknown check selector" in capsys.readouterr().err


def test_diff_lines_scopes_findings_to_added_and_modified_lines(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    init_repo(tmp_path, {"legacy.py": "# pre-existing line 1\nvalue = 1\n"})
    (tmp_path / "legacy.py").write_text("# pre-existing line 1\nvalue = 2\n# added line 3\n", encoding="utf-8")

    assert main(["check", "--changed", "--diff-lines", "--json"]) == 1
    document = json_object(json.loads(capsys.readouterr().out))
    findings = document["findings"]
    assert isinstance(findings, list)
    assert [(json_object(entry)["path"], json_object(entry)["line"]) for entry in findings] == [("legacy.py", 3)]

    assert main(["check", ".", "--diff-lines"]) == 2


def test_ignore_comments_do_not_suppress_findings(
    run_pristine: RunPristine, capsys: pytest.CaptureFixture[str]
) -> None:
    source = "from typing import Any\nvalue: Any = 1  # pristine: ignore\n"
    run_pristine({"ignored.py": source})
    assert main(["check", "ignored.py", "--json"]) == 1
    document = json_object(json.loads(capsys.readouterr().out))
    assert "suppressed" not in json_object(document["summary"])
    findings = document["findings"]
    assert isinstance(findings, list)
    assert {json_object(entry)["check_id"] for entry in findings} >= {"SAFE-14", "STR-4"}


def test_project_validates_pristine_contract(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    (tmp_path / "Makefile").write_text("dev:\n\ttrue\ncheck:\n\ttrue\ncheck-all: check\n", encoding="utf-8")
    (tmp_path / "pristine.toml").write_text('bad_key = ["nope"]\n', encoding="utf-8")

    assert main(["project", ".", "--json"]) == 3
    document = json_object(json.loads(capsys.readouterr().out))
    assert document["verification_status"] == "incomplete"
