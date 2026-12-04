from pathlib import Path

import pytest

from pristine.checks.testing import reachability_of_tests
from pristine.checks.testing.reachability_of_tests import CHECK_ID, MESSAGE, check_test_reachability
from pristine.reports.findings import Finding, Severity


def _python_body(prefix: str, lines: int = 20) -> str:
    return "\n".join(f"def {prefix}_{index}() -> int:\n    return {index}" for index in range(lines // 2)) + "\n"


def _ts_body(prefix: str, lines: int = 20) -> str:
    return (
        "\n".join(
            f"export function {prefix}{index}(): number {{\n  return {index};\n}}" for index in range(lines // 3 + 1)
        )
        + "\n"
    )


def _run_reachability(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, files: dict[str, str], checked: list[str] | None = None
) -> list[Finding]:
    monkeypatch.chdir(tmp_path)
    for rel_path, content in files.items():
        full = tmp_path / rel_path
        full.parent.mkdir(parents=True, exist_ok=True)
        full.write_text(content, encoding="utf-8")
    return check_test_reachability(sorted(files) if checked is None else checked)


def test_flags_untested_python_module_and_allows_direct_and_transitive_reachability(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "src/__init__.py": "",
        "src/tested.py": "from src.transitive import tr_0\n" + _python_body("tested"),
        "src/transitive.py": _python_body("tr"),
        "src/untested.py": _python_body("orphan"),
        "tests/test_app.py": "from src.tested import tested_0\ndef test_ok() -> None:\n    assert tested_0() == 0\n",
    }
    findings = _run_reachability(tmp_path, monkeypatch, files)
    assert len(findings) == 1
    assert findings[0].check_id == CHECK_ID
    assert findings[0].severity == Severity.WARNING
    assert findings[0].path == "src/untested.py"
    assert findings[0].message == MESSAGE


def test_flags_untested_script_module_when_script_tests_exist(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "src/covered.ts": "import { helper0 } from './helper';\nexport const v = helper0();\n" + _ts_body("cov"),
        "src/helper.ts": _ts_body("helper"),
        "src/orphan.ts": _ts_body("orphan"),
        "tests/app.test.ts": "import { v } from '../src/covered';\nexport const check = v;\n",
    }
    findings = _run_reachability(tmp_path, monkeypatch, files)
    assert [(finding.path, finding.severity) for finding in findings] == [("src/orphan.ts", Severity.WARNING)]


def test_partitions_ecosystems_and_skips_ecosystem_without_tests(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "src/__init__.py": "",
        "src/app.py": _python_body("py"),
        "web/app.ts": _ts_body("ts"),
        "tests/test_app.py": "from src.app import py_0\ndef test_py() -> None:\n    assert py_0() == 0\n",
    }
    assert _run_reachability(tmp_path, monkeypatch, files) == []

    no_tests = {"src/app.py": _python_body("py"), "web/app.ts": _ts_body("ts")}
    assert _run_reachability(tmp_path, monkeypatch, no_tests) == []


def test_exempts_small_barrels_types_migrations_entrypoints_stories_and_generated_files(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "src/__init__.py": "",
        "src/covered.py": _python_body("cov"),
        "src/tiny.py": "def tiny() -> int:\n    return 1\n",
        "src/types.py": _python_body("t"),
        "src/schemas.py": _python_body("s"),
        "src/paths.py": _python_body("p"),
        "src/__main__.py": _python_body("m"),
        "src/generated_mod.py": "# @generated\n" + _python_body("g"),
        "migrations/001_init.py": _python_body("mig"),
        "alembic/env.py": _python_body("al"),
        "tests/test_covered.py": "from src.covered import cov_0\ndef test_ok() -> None:\n    assert cov_0() == 0\n",
        "web/covered.ts": _ts_body("w"),
        "web/index.ts": "\n".join(f"export const k{i} = {i};" for i in range(25)) + "\n",
        "web/ambient.d.ts": _ts_body("d"),
        "web/Button.stories.tsx": _ts_body("st"),
        "web/covered.test.ts": "import { w0 } from './covered';\nexport const ok = w0();\n",
    }
    assert _run_reachability(tmp_path, monkeypatch, files) == []


def test_follows_python_dash_m_subprocess_worker_edges(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "pkg/__init__.py": "",
        "pkg/runner.py": 'import sys\nCMD = (sys.executable, "-m", "pkg.worker")\n' + _python_body("run"),
        "pkg/worker.py": _python_body("work"),
        "tests/test_runner.py": "from pkg.runner import run_0\ndef test_run() -> None:\n    assert run_0() == 0\n",
    }
    assert _run_reachability(tmp_path, monkeypatch, files) == []


def test_propagates_parent_inits_python_m_package_main_and_exempts_configs_and_mts_dts(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "pkg/__init__.py": "from pkg.boot import boot_0\n",
        "pkg/boot.py": _python_body("boot"),
        "pkg/sub/__init__.py": "",
        "pkg/sub/mod.py": _python_body("mod"),
        "pkg/__main__.py": "from pkg.cli import cli_0\n" + _python_body("main"),
        "pkg/cli.py": _python_body("cli"),
        "tests/test_pkg.py": (
            'import sys\nfrom pkg.sub.mod import mod_0\nCMD = (sys.executable, "-m", "pkg")\n'
            "def test_ok() -> None:\n    assert mod_0() == 0\n"
        ),
        "web/covered.ts": _ts_body("w"),
        "web/types.d.mts": _ts_body("dm"),
        "web/types.d.cts": _ts_body("dc"),
        "web/vite.config.ts": _ts_body("vc"),
        "web/vitest.config.ts": _ts_body("vtc"),
        "web/covered.test.ts": "import { w0 } from './covered';\nexport const ok = w0();\n",
    }
    assert _run_reachability(tmp_path, monkeypatch, files) == []


def test_evaluates_barrels_lazily_only_for_unreachable_candidates(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    seen: list[str] = []
    real_is_barrel = reachability_of_tests.is_pure_barrel
    real_graph = reachability_of_tests.repository_import_graph

    def spy_barrel(path: str, text: str) -> bool:
        seen.append(path)
        return real_is_barrel(path, text)

    def full_graph(
        paths: list[str],
    ) -> tuple[dict[str, reachability_of_tests.SourceFile], list[reachability_of_tests.ImportEdge]]:
        return real_graph(sorted({*paths, "web/out_of_scope.ts", "web/covered.test.ts"}))

    monkeypatch.setattr(reachability_of_tests, "is_pure_barrel", spy_barrel)
    monkeypatch.setattr(reachability_of_tests, "repository_import_graph", full_graph)
    files = {
        "web/covered.ts": _ts_body("cov"),
        "web/out_of_scope.ts": _ts_body("oos"),
        "web/orphan.ts": _ts_body("orp"),
        "web/covered.test.ts": "import { cov0 } from './covered';\nexport const ok = cov0();\n",
    }
    findings = _run_reachability(tmp_path, monkeypatch, files, checked=["web/covered.ts", "web/orphan.ts"])
    assert [f.path for f in findings] == ["web/orphan.ts"]
    assert seen == ["web/orphan.ts"]
