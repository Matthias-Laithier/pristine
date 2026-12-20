import json
from pathlib import Path

import pytest

from pristine.cli.main import main
from tests.checks.core.readability.test_duplicate_types import TS_USER_B
from tests.checks.core.readability.test_function_clones import SETTLE_BODY, module
from tests.checks.core.readability.test_script_function_clones import ARROW, FUNCTION
from tests.checks.core.readability.test_script_structural_clones import INVOICE_FN, ORDER_ARROW
from tests.checks.core.readability.test_structural_clones import SETTLE_INVOICE, SETTLE_ORDER
from tests.checks.core.readability.test_structural_clones import module as structural
from tests.conftest import parsed_report, run_git, run_rust

SWALLOWED = "try:\n    load()\nexcept Exception:\n    pass\n"


@pytest.fixture(autouse=True)
def repository(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.chdir(tmp_path)
    run_git(tmp_path, "init", "--quiet")


def compare(capsys: pytest.CaptureFixture[str], check: str, *scope: str, expected: int) -> None:
    args = ["check", *scope, "--only", check, "--json", "--fail-on-warning"]
    assert main(args) == expected
    reference = parsed_report(capsys.readouterr().out)
    assert reference["summary"]["by_check"] == ({check: 1} if expected else {})
    for options in ([], ["--no-cache"], ["--no-cache", "--in-process"]):
        code, output = run_rust("release", *args, *options)
        assert code == expected
        assert parsed_report(output) == reference


@pytest.mark.parametrize("profile", ["debug", "release"])
def test_parallel_graph_completes_with_two_threads(profile: str) -> None:
    Path("app.ts").write_text("export const sum = (a: number, b: number) => a + b;\n")
    code, output = run_rust(profile, "check", ".", "--no-cache", "--json")
    assert code == 0
    assert parsed_report(output)["summary"]["checked_files"] == 1


def test_catalog_preserves_reference_ids(capsys: pytest.CaptureFixture[str]) -> None:
    assert main(["checks", "--json"]) == 0
    reference = json.loads(capsys.readouterr().out)
    code, output = run_rust("release", "checks", "--json")
    assert code == 0
    entries = {item["check_id"]: item["checked_by"] for item in json.loads(output)}
    assert entries.items() >= {(item["check_id"], item["checked_by"]) for item in reference}


def test_native_catalog_filters_language_and_group() -> None:
    assert run_rust("release", "checks", "PROJ", "--language", "rust") == (0, "")
    code, text = run_rust("release", "checks", "SAFE-42", "--language", "rust")
    assert code == 0
    assert text.startswith("SAFE-42 ")
    code, output = run_rust("release", "checks", "--language", "Rust", "--json")
    assert code == 0
    entries = json.loads(output)
    assert all("rust" in item["languages"] for item in entries)
    ids = {item["check_id"] for item in entries}
    assert {"STR-22", "STR-32", "DEP-4", "SAFE-42", "SAFE-44", "TEST-2"} <= ids
    assert ids.isdisjoint({"STR-7", "DEP-1", "DEP-2", "SAFE-11", "SAFE-14", "PROJ-1"})
    code, output = run_rust("release", "checks", "SAFE", "--language", "rust", "--json")
    assert code == 0
    assert json.loads(output) == [entry for entry in entries if entry["check_id"].startswith("SAFE-")]
    code, output = run_rust("release", "checks", "--language", "sql", "--json")
    assert code == 0
    sql_entries = json.loads(output)
    assert sql_entries and all("sql" in entry["languages"] for entry in sql_entries)
    assert "SAFE-12" in {entry["check_id"] for entry in sql_entries}


def test_native_catalog_distinguishes_javascript_from_typescript() -> None:
    typed = {"STR-16", "STR-23", "SAFE-11", "SAFE-14"}
    for language in ("javascript", "typescript"):
        code, output = run_rust("release", "checks", "--language", language, "--json")
        assert code == 0
        ids = {entry["check_id"] for entry in json.loads(output)}
        assert {"STR-13", "DEP-4"} <= ids
        assert ids & typed == (typed if language == "typescript" else set())


@pytest.mark.parametrize(
    ("check", "extension", "first", "second"),
    [
        ("STR-10", "py", module("invoice", SETTLE_BODY), module("order", SETTLE_BODY)),
        ("STR-10", "ts", FUNCTION, ARROW),
        ("STR-22", "py", structural("invoice", "invoice", SETTLE_INVOICE), structural("order", "order", SETTLE_ORDER)),
        ("STR-22", "ts", INVOICE_FN, ORDER_ARROW),
        ("STR-23", "ts", TS_USER_B, TS_USER_B),
    ],
)
def test_scope_keeps_unchanged_peers(
    capsys: pytest.CaptureFixture[str], tmp_path: Path, check: str, extension: str, first: str, second: str
) -> None:
    Path(f"invoice.{extension}").write_text(first)
    target = Path(f"order.{extension}")
    target.write_text("")
    commit(tmp_path, "seed")
    target.write_text(second)
    for scope in ([target.name], ["--changed"], ["--diff", "HEAD"]):
        compare(capsys, check, *scope, expected=1)


def commit(root: Path, message: str) -> None:
    run_git(root, "add", ".")
    run_git(root, "-c", "user.name=Fixture", "-c", "user.email=test@example.com", "commit", "-qm", message)


def test_contract_change_invalidates_file(capsys: pytest.CaptureFixture[str], isolated_result_cache: Path) -> None:
    Path("locations.py").write_text('def load():\n    return open("data/report.csv")\n')
    contract = Path("pristine.toml")
    contract.write_text('path_files = ["locations.py"]\n')
    run_rust("release", "check", "locations.py")
    assert list(isolated_result_cache.glob("outcomes-*.bin"))
    compare(capsys, "STR-14", "locations.py", expected=0)
    contract.unlink()
    compare(capsys, "STR-14", "locations.py", expected=1)


def test_nested_manifest_change_invalidates_dependencies(
    capsys: pytest.CaptureFixture[str], isolated_result_cache: Path
) -> None:
    Path("web/src").mkdir(parents=True)
    Path("web/src/app.ts").write_text('import { describe } from "vitest";\nexport const suite = describe;\n')
    manifest = Path("web/package.json")
    manifest.write_text('{"dependencies":{"vitest":"^2"}}')
    run_rust("release", "check", "web/src")
    assert list(isolated_result_cache.glob("outcomes-*.bin"))
    compare(capsys, "DEP-15", "web/src", expected=0)
    manifest.write_text('{"devDependencies":{"vitest":"^2"}}')
    compare(capsys, "DEP-15", "web/src", expected=1)


def test_migration_uses_live_remote_ref(capsys: pytest.CaptureFixture[str], tmp_path: Path) -> None:
    migration = Path("shop/migrations/0001_initial.py")
    migration.parent.mkdir(parents=True)
    for name in ("email", "phone"):
        migration.write_text(f'def upgrade(op):\n    op.add_column("customers", "{name}")\n')
        commit(tmp_path, name)
    compare(capsys, "SAFE-12", "shop", expected=0)
    run_git(tmp_path, "update-ref", "refs/remotes/origin/main", "HEAD^")
    compare(capsys, "SAFE-12", "shop", expected=1)
