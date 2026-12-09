import os
from collections.abc import Sequence
from pathlib import Path

import pytest

from pristine.checks.definitions import PathCheck
from pristine.reports.findings import Finding, Severity
from pristine.services.outcome_cache import path_cache
from pristine.services.outcome_cache.opening import CacheSession, cache_locations, open_cache_session
from tests.conftest import run_git
from tests.services.outcome_cache.conftest import write

FUTURE_NS = 10_000_000_000


def _init_repo(root: Path, files: dict[str, str]) -> None:
    write(root, files)
    run_git(root, "init", "-q")
    run_git(root, "add", ".")
    run_git(root, "-c", "user.name=Test", "-c", "user.email=test@example.com", "commit", "-q", "-m", "init")


def _session(repo: Path, cache_dir: Path) -> CacheSession:
    locations = cache_locations([repo], str(cache_dir))
    assert locations is not None
    session = open_cache_session(locations, None)
    assert session is not None
    return session


def _store_path(repo: Path, cache_dir: Path) -> Path:
    opened = _session(repo, cache_dir).open_data_store(path_cache.STORE_NAME)
    assert opened is not None
    return opened[0]


def _age_store(repo: Path, cache_dir: Path) -> None:
    store = _store_path(repo, cache_dir)
    assert store.exists()
    st = os.lstat(store)
    os.utime(store, ns=(st.st_atime_ns + FUTURE_NS, st.st_mtime_ns + FUTURE_NS))


def _run_once(
    repo: Path,
    cache_dir: Path,
    checks: list[PathCheck],
    files: list[str],
    ran: list[str],
    *,
    enabled: bool = True,
) -> list[Finding]:
    def runner(active: Sequence[PathCheck]) -> tuple[None, list[Finding]]:
        findings: list[Finding] = []
        for check in active:
            ran.append(check.check_id)
            findings.extend(check.run(files))
        return None, findings

    _, found = path_cache.run_cached_path_checks(checks, files, _session(repo, cache_dir), runner, enabled=enabled)
    return found


def _ran_ids(
    repo: Path, cache_dir: Path, checks: list[PathCheck], files: list[str], *, enabled: bool = True
) -> list[str]:
    ran: list[str] = []
    _run_once(repo, cache_dir, checks, files, ran, enabled=enabled)
    return ran


def test_path_cache_hits_pure_checks_while_keeping_live_check_and_racy_window(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    repo, cache_dir = tmp_path / "repo", tmp_path / "cache"
    _init_repo(repo, {"app.py": "x = 1\n"})
    monkeypatch.chdir(repo)
    pure_finding = Finding("app.py", 1, "DEP-3", Severity.ERROR, "cycle")
    live_finding = Finding("app.py", 1, "SAFE-12", Severity.WARNING, "migration")
    checks = [
        PathCheck("DEP-3", "Cycles", "Cycles", lambda _: [pure_finding]),
        PathCheck("SAFE-12", "Migrations", "Migrations", lambda _: [live_finding]),
    ]

    first_ran: list[str] = []
    assert _run_once(repo, cache_dir, checks, ["app.py"], first_ran) == [pure_finding, live_finding]
    assert first_ran == ["DEP-3", "SAFE-12"]
    assert _ran_ids(repo, cache_dir, checks, ["app.py"]) == ["DEP-3", "SAFE-12"]

    monkeypatch.setattr(path_cache, "RACY_WINDOW_NS", 0)
    monkeypatch.setattr(
        "pristine.files.snapshot.time.time_ns", lambda: os.lstat(repo / "app.py").st_mtime_ns + FUTURE_NS
    )
    _run_once(repo, cache_dir, checks, ["app.py"], [])
    _age_store(repo, cache_dir)

    warm_ran: list[str] = []
    assert _run_once(repo, cache_dir, checks, ["app.py"], warm_ran) == [pure_finding, live_finding]
    assert warm_ran == ["SAFE-12"]
    assert _ran_ids(repo, cache_dir, checks, ["app.py"], enabled=False) == ["DEP-3", "SAFE-12"]


def test_path_cache_invalidates_on_edit_untracked_file_config_and_tampering(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    repo, cache_dir = tmp_path / "repo", tmp_path / "cache"
    _init_repo(repo, {"app.py": "x = 1\n"})
    monkeypatch.chdir(repo)
    monkeypatch.setattr(path_cache, "RACY_WINDOW_NS", 0)
    clock = [os.lstat(repo / "app.py").st_mtime_ns + FUTURE_NS]
    monkeypatch.setattr("pristine.files.snapshot.time.time_ns", lambda: clock[0])
    checks = [PathCheck("DEP-3", "Cycles", "Cycles", lambda ps: [Finding(ps[0], 1, "DEP-3", Severity.ERROR, "c")])]

    assert _ran_ids(repo, cache_dir, checks, ["app.py"]) == ["DEP-3"]
    _age_store(repo, cache_dir)
    assert _ran_ids(repo, cache_dir, checks, ["app.py"]) == []

    for filename, content in (("app.py", "x = 2\n"), ("extra.py", "y = 3\n"), (".pristine.toml", "exclude = []\n")):
        (repo / filename).write_text(content)
        clock[0] += FUTURE_NS
        assert _ran_ids(repo, cache_dir, checks, ["app.py"]) == ["DEP-3"]
        _age_store(repo, cache_dir)
        assert _ran_ids(repo, cache_dir, checks, ["app.py"]) == []

    _store_path(repo, cache_dir).write_bytes(b"0" * 64 + b"\n{}")
    assert _ran_ids(repo, cache_dir, checks, ["app.py"]) == ["DEP-3"]
