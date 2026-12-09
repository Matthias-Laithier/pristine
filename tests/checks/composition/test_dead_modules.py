from pathlib import Path

import pytest

from pristine.checks.composition.architecture.dead_modules.check import CHECK_ID, check_dead_modules
from pristine.checks.composition.architecture.dead_modules.entrypoint_roots import _collect_strings
from pristine.reports.findings import Finding, Severity
from tests.conftest import run_git


def _run_on_tree(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, files: dict[str, str], subset: list[str] | None = None
) -> list[Finding]:
    tmp_path.mkdir(parents=True, exist_ok=True)
    monkeypatch.chdir(tmp_path)
    for rel, content in files.items():
        target = tmp_path / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
    code_paths = [p for p in sorted(files) if p.endswith((".py", ".ts", ".tsx", ".js", ".jsx"))]
    return check_dead_modules(code_paths if subset is None else subset)


def test_flags_unreachable_zero_importer_and_test_only_python_modules(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "pyproject.toml": '[project.scripts]\napp = "pkg.runner:run"\n',
        "pkg/__init__.py": "",
        "pkg/runner.py": "from pkg.used import work\ndef run() -> int:\n    return work()\n",
        "pkg/used.py": "def work() -> int:\n    return 1\n",
        "pkg/dead.py": "def unused() -> int:\n    return 2\n",
        "pkg/only_tested.py": "def helper() -> int:\n    return 3\n",
        "tests/test_pkg.py": "from pkg.only_tested import helper\ndef test_it() -> None:\n    assert helper() == 3\n",
    }
    findings = _run_on_tree(tmp_path, monkeypatch, files)
    assert [(f.path, f.check_id, f.severity) for f in findings] == [
        ("pkg/dead.py", CHECK_ID, Severity.WARNING),
        ("pkg/only_tested.py", CHECK_ID, Severity.WARNING),
    ]
    assert "zero importers" in findings[0].message
    assert "only imported by tests" in findings[1].message


def test_precision_safety_valve_returns_empty_without_entrypoints(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "lib/alpha.py": "def a() -> int:\n    return 1\n",
        "lib/beta.py": "def b() -> int:\n    return 2\n",
    }
    assert _run_on_tree(tmp_path, monkeypatch, files) == []


def test_discovers_package_json_index_html_and_root_dirs_and_contract_entrypoints(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    web_files = {
        "package.json": '{"main": "./src/lib_entry.ts", "exports": {".": {"import": "./dist/exported.js"}}}',
        "index.html": '<!doctype html><script type="module" src="/src/boot.tsx"></script>',
        "src/lib_entry.ts": "export const lib = 1;\n",
        "src/exported.ts": "export const exp = 2;\n",
        "src/boot.tsx": "import { used } from './used';\nexport const v = used;\n",
        "src/used.ts": "export const used = 3;\n",
        "src/pages/home.tsx": "export const Home = () => null;\n",
        "src/orphan.ts": "export const orphan = 4;\n",
    }
    web_findings = _run_on_tree(tmp_path / "web", monkeypatch, web_files)
    assert [(f.path, f.severity) for f in web_findings] == [("src/orphan.ts", Severity.WARNING)]

    contract_files = {
        "pristine.toml": 'entrypoints = ["custom/entry.py"]\n',
        "custom/entry.py": "from custom.dep import val\nX = val\n",
        "custom/dep.py": "val = 1\n",
        "custom/dead.py": "dead = 2\n",
    }
    contract_findings = _run_on_tree(tmp_path / "contract", monkeypatch, contract_files)
    assert [(f.path, f.severity) for f in contract_findings] == [("custom/dead.py", Severity.WARNING)]


def test_package_root_init_with_all_entry_points_and_main_guard(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "pyproject.toml": '[project.entry-points."my.plugins"]\nplug = "pkg.plugin:load"\n',
        "pkg/__init__.py": 'from pkg.api import greet\n__all__ = ["greet"]\n',
        "pkg/api.py": "def greet() -> str:\n    return 'hi'\n",
        "pkg/plugin.py": "def load() -> int:\n    return 1\n",
        "pkg/worker.py": 'def run() -> None:\n    return None\nif __name__ == "__main__":\n    run()\n',
        "pkg/dead.py": "VAL = 9\n",
    }
    findings = _run_on_tree(tmp_path, monkeypatch, files)
    assert [(f.path, f.severity) for f in findings] == [("pkg/dead.py", Severity.WARNING)]


def test_subset_scan_in_git_repo_reports_only_checked_files(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    repo = tmp_path / "repo"
    repo.mkdir()
    run_git(repo, "init")
    files = {
        "pkg/main.py": "from pkg.used import a\nX = a\n",
        "pkg/used.py": "a = 1\n",
        "pkg/dead_one.py": "b = 2\n",
        "pkg/dead_two.py": "c = 3\n",
    }
    findings = _run_on_tree(repo, monkeypatch, files, subset=["pkg/dead_one.py"])
    assert [f.path for f in findings] == ["pkg/dead_one.py"]
    assert _run_on_tree(repo, monkeypatch, files, subset=["pkg/used.py"]) == []


def test_exempts_tool_configs_declarations_and_web_worker_urls(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "index.html": '<script type="module" src="/src/main.ts"></script>\n',
        "vite.config.ts": "export default {};\n",
        "src/types.d.ts": "export type Id = string;\n",
        "src/main.ts": "export const w = new Worker(new URL('./worker.ts', import.meta.url));\n",
        "src/worker.ts": "self.onmessage = () => {};\n",
    }
    assert _run_on_tree(tmp_path, monkeypatch, files) == []


def test_nested_manifests_nextjs_app_router_and_deep_exports_json(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    nested: object = "./src/deep.ts"
    for _ in range(1100):
        nested = [nested]
    assert _collect_strings(nested) == []

    files = {
        "backend/pyproject.toml": '[project.scripts]\nrun = "pkg.cli:main"\n',
        "backend/src/pkg/__init__.py": "",
        "backend/src/pkg/cli.py": "from pkg.core import work\ndef main() -> int:\n    return work()\n",
        "backend/src/pkg/core.py": "def work() -> int:\n    return 1\n",
        "packages/web/package.json": '{"main": "./dist/index.js"}',
        "packages/web/src/index.ts": "import { helper } from './helper';\nexport const out = helper;\n",
        "packages/web/src/helper.ts": "export const helper = 2;\n",
        "packages/web/src/app/dashboard/page.tsx": "export default function Page() { return null; }\n",
        "packages/web/src/app/layout.tsx": "export default function Layout() { return null; }\n",
        "packages/web/src/middleware.ts": "export function middleware() { return null; }\n",
        "packages/web/src/main.jsx": "export const boot = 1;\n",
        "packages/web/src/orphan.ts": "export const dead = 9;\n",
    }
    findings = _run_on_tree(tmp_path, monkeypatch, files)
    assert [f.path for f in findings] == ["packages/web/src/orphan.ts"]
