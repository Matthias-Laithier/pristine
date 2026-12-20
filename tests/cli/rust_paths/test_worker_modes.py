from pathlib import Path

import pytest

from tests.conftest import parsed_report, run_rust


@pytest.fixture
def mixed_repo(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.chdir(tmp_path)
    sources = {
        "app.py": "try:\n    load()\nexcept Exception:\n    pass\n",
        "widget.tsx": "export const Badge = () => <span/>;\n",
        "first.ts": 'import {second} from "./second";\nexport const first = () => second();\n',
        "second.ts": 'import {first} from "./first";\nexport const second = () => first();\n',
        "app.js": "export const app = 1;\n",
        "app.rs": 'fn load() { std::fs::read("app").ok(); }\n',
        "notes.md": "Notes\n",
    }
    for path, text in sources.items():
        Path(path).write_text(text, encoding="utf-8")


@pytest.mark.usefixtures("mixed_repo")
@pytest.mark.parametrize("extra", [(), ("--only", "SAFE-4"), ("--triage", "topo"), ("--only", "DEP-3")])
def test_threads_preserve_worker_report_and_parse_gaps(extra: tuple[str, ...]) -> None:
    Path("broken.py").write_text("def broken(:\n", encoding="utf-8")
    args = ("check", ".", "--json", "--no-cache", *extra)
    isolated = run_rust("debug", *args)
    assert parsed_report(isolated[1])["summary"]["unchecked_files"] == 1
    for jobs in ("1", "3"):
        assert run_rust("debug", *args, "--in-process", "--jobs", jobs) == isolated


@pytest.mark.usefixtures("mixed_repo")
def test_switch_worker_modes_between_cached_runs(isolated_result_cache: Path) -> None:
    args = ("check", ".", "--json", "--jobs", "2")
    expected = run_rust("debug", *args, "--no-cache")
    assert run_rust("debug", *args, "--in-process") == expected
    assert list(isolated_result_cache.glob("outcomes-*.bin"))
    assert run_rust("debug", *args) == expected
    Path("second.ts").write_text("export const second = () => 1;\n", encoding="utf-8")
    changed = run_rust("debug", *args, "--no-cache")
    assert changed != expected
    assert run_rust("debug", *args) == changed
    assert run_rust("debug", *args, "--in-process") == changed
