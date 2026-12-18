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
    for options in ([], ["--no-cache"]):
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


def test_contract_change_invalidates_file(capsys: pytest.CaptureFixture[str]) -> None:
    Path("locations.py").write_text('def load():\n    return open("data/report.csv")\n')
    contract = Path("pristine.toml")
    contract.write_text('path_files = ["locations.py"]\n')
    compare(capsys, "STR-14", "locations.py", expected=0)
    contract.unlink()
    compare(capsys, "STR-14", "locations.py", expected=1)


def test_nested_manifest_change_invalidates_dependencies(capsys: pytest.CaptureFixture[str]) -> None:
    Path("web/src").mkdir(parents=True)
    Path("web/src/app.ts").write_text('import { describe } from "vitest";\nexport const suite = describe;\n')
    manifest = Path("web/package.json")
    manifest.write_text('{"dependencies":{"vitest":"^2"}}')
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


def test_repeated_directory_names_have_distinct_cache_keys(monkeypatch: pytest.MonkeyPatch) -> None:
    Path("app/app").mkdir(parents=True)
    Path("app/data.py").write_text("value = 1\n")
    Path("app/app/data.py").write_text(SWALLOWED)
    args = ("check", "app/data.py", "--only", "SAFE-4", "--json")
    assert run_rust("release", *args)[0] == 0
    monkeypatch.chdir("app")
    code, output = run_rust("release", *args)
    assert code == 1
    assert parsed_report(output)["summary"]["by_check"] == {"SAFE-4": 1}


@pytest.mark.parametrize("warm_from", [".", "app"])
def test_cached_diff_lines_follow_current_directory(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, warm_from: str
) -> None:
    Path("app").mkdir()
    file = Path("app/data.py")
    file.write_text("value = 1\n")
    commit(tmp_path, "seed")
    file.write_text(SWALLOWED)
    monkeypatch.chdir(tmp_path / warm_from)
    assert run_rust("release", "check", ".", "--only", "SAFE-4")[0] == 1
    monkeypatch.chdir(tmp_path / ("app" if warm_from == "." else "."))
    args = ("check", "--changed", "--diff-lines", "--context", "--only", "SAFE-4")
    fresh = run_rust("release", *args, "--no-cache")
    assert fresh[0] == 1
    assert run_rust("release", *args) == fresh


@pytest.mark.parametrize("warm_from", [".", "tests"])
def test_cached_clone_facts_respect_test_directory_scope(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, warm_from: str
) -> None:
    Path("tests").mkdir()
    for name in ("invoice", "order"):
        Path(f"tests/{name}.py").write_text(module(name, SETTLE_BODY))
    args = ("check", ".", "--only", "STR-10", "--fail-on-warning", "--json")
    monkeypatch.chdir(tmp_path / warm_from)
    assert run_rust("release", *args)[0] == int(warm_from == "tests")
    monkeypatch.chdir(tmp_path / ("tests" if warm_from == "." else "."))
    fresh = run_rust("release", *args, "--no-cache")
    assert fresh[0] == int(warm_from == ".")
    assert run_rust("release", *args) == fresh


def test_parent_scan_rechecks_modified_child_repo_file(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("PRISTINE_CACHE_DIR", raising=False)
    repo = tmp_path / "app"
    (repo / "app").mkdir(parents=True)
    run_git(repo, "init", "--quiet")
    for folder in (repo, repo / "app"):
        (folder / "data.py").write_text("value = 1\n")
    args = ("check", "app", "--only", "SAFE-4", "--json")
    assert run_rust("release", *args)[0] == 0
    assert (repo / ".pristine_cache").is_dir()
    (repo / "data.py").write_text(SWALLOWED)
    fresh = run_rust("release", *args, "--no-cache")
    assert fresh[0] == 1
    assert run_rust("release", *args) == fresh
