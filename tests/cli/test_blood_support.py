import json
from pathlib import Path

import pytest

from tests.conftest import json_list, json_object, json_text, parsed_report, run_rust

REQUIRED_BLOOD_CHECKS = (
    "STR-1",
    "STR-2",
    "STR-3",
    "STR-4",
    "STR-5",
    "STR-8",
    "STR-10",
    "STR-21",
    "STR-24",
    "STR-32",
    "STR-33",
    "STR-35",
    "DEP-3",
    "SAFE-1",
    "SAFE-4",
    "SAFE-9",
    "SAFE-27",
    "SAFE-37",
    "SAFE-38",
    "SAFE-44",
    "TEST-2",
    "TEST-3",
    "TEST-4",
    "TEST-7",
    "TEST-9",
)

BLOOD_DEFECT_FIXTURE = {
    "package.blood": 'Package { name: "demo", entry: "demo.main" }\n',
    "src/a.blood": (
        "namespace demo.a\n"
        "// unnecessary comment\n"
        "pub fn bad(a: bool, b: bool, c: bool) -> str needs { std.sys.Env } {\n"
        '    let token = std.sys.Env.var("API_KEY") ?? "hardcoded-secret-123456"\n'
        "    demo.b.ping()\n"
        "    token\n"
        "}\n"
        "pub fn swallow() {\n"
        "    let _ = try { fail .NotFound } catch { _ => () }\n"
        "}\n"
    ),
    "src/b.blood": ("namespace demo.b\npub fn ping() {\n    let _ = demo.a.swallow()\n}\n"),
    "src/weak_tests.blood": (
        'namespace demo.a\ntest "empty test" {\n    let x = 1\n}\ntest "tautology" {\n    assert true\n}\n'
    ),
}


def _write_files(root: Path, files: dict[str, str]) -> None:
    for relative, content in files.items():
        target = root / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")


def test_checks_catalog_lists_blood_language() -> None:
    code, output = run_rust("release", "checks", "--language", "blood", "--json")
    assert code == 0
    entries = [json_object(item) for item in json_list(json.loads(output))]
    ids = {json_text(entry["check_id"]) for entry in entries}
    for required in REQUIRED_BLOOD_CHECKS:
        assert required in ids


def test_blood_file_and_path_checks_detect_real_defects(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    _write_files(tmp_path, BLOOD_DEFECT_FIXTURE)
    monkeypatch.chdir(tmp_path)
    code, output = run_rust("release", "check", "src", "--json", "--fail-on-warning", "--no-cache")
    assert code == 1
    report = parsed_report(output)
    assert report["summary"]["checked_files"] == 3
    assert report["summary"]["unchecked_files"] == 0
    by_check = report["summary"]["by_check"]
    for expected in ("STR-4", "STR-33", "DEP-3", "SAFE-1", "SAFE-4", "TEST-2", "TEST-4", "TEST-7"):
        assert by_check.get(expected, 0) >= 1, f"expected {expected} in {by_check}"


def test_blood_bans_tests_outside_tests_folder(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    _write_files(
        tmp_path,
        {
            "src/inline.blood": (
                "namespace demo\n"
                "pub fn add(a: u64, b: u64) -> u64 { a + b }\n"
                'test "inline test in source" {\n'
                "    assert(add(1, 2) == 3)\n"
                "}\n"
            ),
            "src/foo_tests.blood": ('namespace demo\ntest "misplaced file" {\n    assert(1 + 1 == 2)\n}\n'),
            "tests/ok_tests.blood": ('namespace demo\ntest "valid test" {\n    assert(1 + 1 == 2)\n}\n'),
        },
    )
    monkeypatch.chdir(tmp_path)
    code, output = run_rust("release", "check", "src", "tests", "--only", "TEST-2", "--json", "--no-cache")
    assert code == 1
    report = parsed_report(output)
    findings = report["findings"]
    flagged_paths = {f["path"] for f in findings}
    assert "src/inline.blood" in flagged_paths
    assert "src/foo_tests.blood" in flagged_paths
    assert "tests/ok_tests.blood" not in flagged_paths
    assert all(f["severity"] == "error" for f in findings)


def test_blood_rejects_block_comments_as_parse_error(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    _write_files(tmp_path, {"src/bad.blood": "namespace demo\n/* illegal in Blood */\npub fn ok() {}\n"})
    monkeypatch.chdir(tmp_path)
    code, output = run_rust("release", "check", "src", "--json", "--no-cache")
    assert code == 3
    report = parsed_report(output)
    assert report["summary"]["unchecked_files"] == 1
    assert report["verification_status"] == "incomplete"


def test_blood_project_check_passes_for_clean_blood_repo(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    _write_files(
        tmp_path,
        {
            "package.blood": 'Package { name: "demo", entry: "demo.main" }\n',
            "package.lock": "[]\n",
            "Makefile": (
                ".PHONY: dev check check-all\n"
                "dev:\n"
                "\tblood run\n"
                "check:\n"
                "\tblood check\n"
                "\tblood lint\n"
                "\tblood test\n"
                "\tpristine check src\n"
                "\tpristine project .\n"
                "check-all: check\n"
            ),
            "src/main.blood": "namespace demo\npub fn main() -> u8 { 0 }\n",
        },
    )
    monkeypatch.chdir(tmp_path)
    code, output = run_rust("release", "project", ".", "--json")
    assert code == 0, output
    report = parsed_report(output)
    assert report["summary"]["errors"] == 0
    assert report["summary"]["warnings"] == 0
