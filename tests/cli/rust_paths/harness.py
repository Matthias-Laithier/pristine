from collections.abc import Mapping
from pathlib import Path

import pytest

from tests.conftest import parsed_report, run_git, run_rust
from tests.report_types import JsonReport

CARGO_TOML = '[package]\nname = "demo"\nversion = "0.1.0"\nedition = "2024"\n'


def write_crate(root: Path, files: Mapping[str, str], *, manifest: str = CARGO_TOML) -> None:
    payload = {"Cargo.toml": manifest, **files}
    for relative, content in payload.items():
        target = root / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")


def commit_all(root: Path, message: str) -> None:
    run_git(root, "add", ".")
    run_git(root, "-c", "user.name=Fixture", "-c", "user.email=test@example.com", "commit", "-qm", message)


def run_rust_check(root: Path, monkeypatch: pytest.MonkeyPatch, *args: str) -> tuple[int, JsonReport]:
    monkeypatch.chdir(root)
    code, output = run_rust("release", "check", ".", "--json", "--fail-on-warning", "--no-cache", *args)
    report = parsed_report(output)
    assert report["summary"]["unchecked_files"] == 0
    assert report["summary"]["verification_failures"] == 0
    return code, report


def assert_positive_matrix(report: JsonReport, expected: Mapping[str, str]) -> None:
    by_check = report["summary"]["by_check"]
    for check_id, expected_path in expected.items():
        assert by_check.get(check_id, 0) >= 1, f"expected {check_id} to fire; observed {sorted(by_check)}"
        paths = [finding["path"] for finding in report["findings"] if finding["check_id"] == check_id]
        assert expected_path in paths, f"expected {check_id} on {expected_path}; observed paths {paths}"
