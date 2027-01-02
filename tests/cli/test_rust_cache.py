from pathlib import Path

import pytest

from tests.conftest import parsed_report, run_git, run_rust

SWALLOWED = "try:\n    load()\nexcept Exception:\n    pass\n"
SETTLE_BODY = """    total = 0
    for line in order.lines:
        if line.refunded:
            continue
        total += line.amount
    order.total = total
    return total
"""


def module(name: str, body: str, header: str = "") -> str:
    return f'{header}def {name}(order):\n    """Settle the order."""\n{body}'


def clone_count(output: str) -> int:
    return parsed_report(output)["summary"]["by_check"].get("STR-10", 0)


def commit(directory: Path, message: str) -> None:
    run_git(directory, "add", ".")
    run_git(directory, "-c", "user.name=Test", "-c", "user.email=test@example.com", "commit", "-qm", message)


@pytest.fixture(autouse=True)
def repository(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.chdir(tmp_path)
    monkeypatch.delenv("PRISTINE_CACHE_DIR", raising=False)
    run_git(tmp_path, "init", "--quiet")


def test_repeated_directory_names_have_distinct_cache_keys(monkeypatch: pytest.MonkeyPatch) -> None:
    Path("app/app").mkdir(parents=True)
    Path("app/data.py").write_text("value = 1\n")
    Path("app/app/data.py").write_text(SWALLOWED)
    args = ("check", "app/data.py", "--json")
    run_rust("release", "check", args[1])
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
    run_rust("release", "check", ".")
    assert run_rust("release", "check", ".")[0] == 1
    monkeypatch.chdir(tmp_path / ("app" if warm_from == "." else "."))
    args = ("check", "--changed", "--diff-lines", "--context")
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
    args = ("check", ".", "--json")
    monkeypatch.chdir(tmp_path / warm_from)
    run_rust("release", "check", ".")
    assert clone_count(run_rust("release", *args)[1]) == int(warm_from == "tests")
    monkeypatch.chdir(tmp_path / ("tests" if warm_from == "." else "."))
    fresh = run_rust("release", *args, "--no-cache")
    assert clone_count(fresh[1]) == int(warm_from == ".")
    assert run_rust("release", *args) == fresh


def test_parent_scan_rechecks_modified_child_repo_file(tmp_path: Path) -> None:
    repo = tmp_path / "app"
    (repo / "app").mkdir(parents=True)
    run_git(repo, "init", "--quiet")
    for folder in (repo, repo / "app"):
        (folder / "data.py").write_text("value = 1\n")
    args = ("check", "app", "--json")
    run_rust("release", "check", args[1])
    assert run_rust("release", *args)[0] == 0
    assert (repo / ".pristine_cache").is_dir()
    (repo / "data.py").write_text(SWALLOWED)
    fresh = run_rust("release", *args, "--no-cache")
    assert fresh[0] == 1
    assert run_rust("release", *args) == fresh
