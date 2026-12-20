import json
from pathlib import Path

import pytest

from tests.cli.rust_paths import (
    test_architecture_paths,
    test_dependency_graph_paths,
    test_structure_paths,
)
from tests.cli.rust_paths.harness import (
    assert_positive_matrix,
    commit_all,
    run_rust_check,
    write_crate,
)
from tests.conftest import run_git, run_rust

MIGRATION_PATH = "migration/src/m20240101_000001_create_users.rs"
MIGRATIONS = {"SAFE-12": MIGRATION_PATH}
TEST_LOCATIONS = {"TEST-2": "src/bin/test_helper.rs", "TEST-9": "src/untested.rs"}
MIGRATION_V1 = 'pub fn up() -> &\'static str { "CREATE TABLE users (id INT);" }\n'
MIGRATION_V2 = 'pub fn up() -> &\'static str { "CREATE TABLE users (id INT, email TEXT);" }\n'
UNTESTED_MODULE = (
    "\n".join(f"pub fn step_{index:02d}(v: u64) -> u64 {{ v + {index} }}" for index in range(1, 23)) + "\n"
)


def test_edited_merged_seaorm_migration(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    run_git(tmp_path, "init", "--quiet")
    write_crate(tmp_path, {"src/lib.rs": "pub fn ok() -> u64 { 1 }\n", MIGRATION_PATH: MIGRATION_V1})
    commit_all(tmp_path, "initial")
    run_git(tmp_path, "update-ref", "refs/remotes/origin/main", "HEAD")
    (tmp_path / MIGRATION_PATH).write_text(MIGRATION_V2, encoding="utf-8")
    code, report = run_rust_check(tmp_path, monkeypatch, "--only", "SAFE-12")
    assert code == 1
    assert_positive_matrix(report, MIGRATIONS)


def test_test_placement_and_untested_production_module(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    write_crate(
        tmp_path,
        {
            "src/lib.rs": "pub mod covered;\npub mod untested;\n",
            "src/covered.rs": UNTESTED_MODULE + "#[test]\nfn smoke() { assert_eq!(step_01(1), 2); }\n",
            "src/untested.rs": UNTESTED_MODULE,
            "src/bin/test_helper.rs": "#[test]\nfn misplaced() { assert_eq!(1 + 1, 2); }\n",
        },
    )
    code, report = run_rust_check(tmp_path, monkeypatch)
    assert code == 1
    assert_positive_matrix(report, TEST_LOCATIONS)
    assert [f["path"] for f in report["findings"] if f["check_id"] == "TEST-9"] == ["src/untested.rs"]


def test_release_catalog_includes_integration_cases() -> None:
    code, output = run_rust("release", "checks", "--language", "rust", "--json")
    assert code == 0
    expected = {item["check_id"] for item in json.loads(output) if item["scope"] == "path"}
    assert "STR-7" not in expected
    covered = (
        test_structure_paths.CLONES
        | test_structure_paths.LAYOUT
        | test_dependency_graph_paths.IMPORTS
        | test_dependency_graph_paths.CONTRACTS
        | test_architecture_paths.ARCHITECTURE
        | MIGRATIONS
        | TEST_LOCATIONS
    )
    assert set(covered) <= expected
