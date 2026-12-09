import json
from pathlib import Path

import pytest

from pristine.cli.filters import _touches_function
from pristine.cli.main import main
from pristine.contract.loading import cwd_exclude_patterns
from pristine.reports.findings import Finding, Severity
from pristine.services.git import _parse_unified_hunks
from pristine.syntax.nodes import FunctionSpan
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


def test_cwd_exclude_patterns_handles_subdir_and_outside_root(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    sub = tmp_path / "app"
    sub.mkdir()
    outside = tmp_path / "other"
    outside.mkdir()
    monkeypatch.chdir(tmp_path)
    assert cwd_exclude_patterns(("generated/**",), sub.resolve().as_posix()) == ["app/generated/**"]
    monkeypatch.chdir(outside)
    expected_root = sub.resolve().as_posix()
    assert cwd_exclude_patterns(("generated/**",), expected_root) == [f"{expected_root}/generated/**"]


def test_touches_function_handles_shared_line_and_str3_inside_span() -> None:
    spans = [FunctionSpan("outer", 1, 20), FunctionSpan("f1", 5, 6), FunctionSpan("f2", 5, 12)]
    assert _touches_function(Finding("a.py", 5, "STR-2", Severity.ERROR, "long"), {10}, spans) is True
    assert _touches_function(Finding("a.py", 15, "STR-3", Severity.WARNING, "nested"), {2}, spans) is True
    assert _touches_function(Finding("a.py", 15, "STR-3", Severity.WARNING, "nested"), {25}, spans) is False


def test_parse_unified_hunks_ignores_hunk_body_headers_and_unescapes_paths(tmp_path: Path) -> None:
    patch = (
        "diff --git a/real.py b/real.py\n"
        "--- a/real.py\n"
        "+++ b/real.py\n"
        "@@ -1,0 +2,2 @@\n"
        "+++ b/hijack.py\n"
        "+x = 1\n"
        "diff --git a/my file.py b/my file.py\n"
        "--- a/my file.py\t\n"
        "+++ b/my file.py\t\n"
        "@@ -1 +1 @@\n"
        "-a\n"
        "+b\n"
        'diff --git "a/dir/\\303\\251.py" "b/dir/\\303\\251.py"\n'
        '--- "a/dir/\\303\\251.py"\n'
        '+++ "b/dir/\\303\\251.py"\n'
        "@@ -0,0 +1,1 @@\n"
        "+c\n"
    )
    parsed = _parse_unified_hunks(tmp_path, patch)
    assert tmp_path / "hijack.py" not in parsed
    assert parsed[tmp_path / "real.py"] == {2, 3}
    assert parsed[tmp_path / "my file.py"] == {1}
    assert parsed[tmp_path / "dir" / "é.py"] == {1}
