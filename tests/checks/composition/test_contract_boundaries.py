import json
from pathlib import Path

import pytest

from pristine.cli.main import main
from tests.conftest import RunPristine, json_object, rule_findings, run_git


def test_enforces_top_down_layers_from_pristine_toml(run_pristine: RunPristine) -> None:
    files = {
        "pristine.toml": 'layers = ["api", "services", "domain"]\n',
        "pkg/__init__.py": "",
        "pkg/api/__init__.py": "",
        "pkg/api/dto.py": "DTO = 1\n",
        "pkg/domain/__init__.py": "",
        "pkg/domain/order.py": "from pkg.api.dto import DTO\nVALUE = DTO\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 1
    assert rule_findings(report, "DEP-7") == [(1, "error")]


def test_enforces_isolated_features_and_forbidden_imports(run_pristine: RunPristine) -> None:
    files = {
        "pristine.toml": (
            'isolated = ["src/features/*"]\n'
            'service_dirs = ["adapters"]\n'
            'exclude = ["generated/**"]\n'
            "\n"
            "[[forbidden_imports]]\n"
            'module = "requests"\n'
            'reason = "use httpx instead"\n'
            'allow_in = ["adapters/**"]\n'
        ),
        "src/features/auth/index.ts": "export const user = 1;\n",
        "src/features/billing/pay.ts": "import { user } from '../auth/index';\nexport const bill = user;\n",
        "app/client.py": "import requests\nCLIENT = requests\n",
        "adapters/http_adapter.py": "import requests\nCLIENT = requests\n",
        "generated/noise.py": "# ignored by contract exclude\nvalue = 1\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 1
    dep7 = [finding for finding in report["findings"] if finding["check_id"] == "DEP-7"]
    assert sorted((finding["path"], finding["line"]) for finding in dep7) == [
        ("app/client.py", 1),
        ("src/features/billing/pay.ts", 1),
    ]
    assert not any(
        finding["path"] == "adapters/http_adapter.py" and finding["check_id"] == "STR-6"
        for finding in report["findings"]
    )
    assert not any(finding["path"] == "generated/noise.py" for finding in report["findings"])


def test_invalid_contract_reports_incomplete_verification(run_pristine: RunPristine) -> None:
    files = {
        "pristine.toml": 'unknown_option = ["oops"]\n',
        "app.py": "value = 1\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 3
    assert report["verification_status"] == "incomplete"


def test_reads_pyproject_tool_pristine_boundaries(run_pristine: RunPristine) -> None:
    files = {
        "pyproject.toml": (
            "[tool.pristine]\n"
            "[[tool.pristine.boundaries]]\n"
            'from = "src/domain/**"\n'
            'forbid = ["src/web/**"]\n'
            'reason = "keep domain pure"\n'
        ),
        "src/web/view.ts": "export const view = 1;\n",
        "src/domain/model.ts": "import { view } from '../web/view';\nexport const model = view;\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 1
    assert rule_findings(report, "DEP-7") == [(1, "error")]


def test_resolves_tsconfig_path_aliases_for_layers_and_cycles(run_pristine: RunPristine) -> None:
    files = {
        "tsconfig.json": '{"compilerOptions": {"baseUrl": ".", "paths": {"@/*": ["src/*"]}}}\n',
        "pristine.toml": 'layers = ["api", "domain"]\n',
        "src/api/dto.ts": "export const dto = 1;\n",
        "src/domain/order.ts": "import { dto } from '@/api/dto';\nexport const order = dto;\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 1
    assert rule_findings(report, "DEP-7") == [(1, "error")]


def test_resolves_vite_tsconfig_references_extends_and_config_dir(run_pristine: RunPristine) -> None:
    files = {
        "tsconfig.base.json": '{"compilerOptions": {"baseUrl": "${configDir}"}}\n',
        "tsconfig.json": '{"compilerOptions": {"baseUrl": "."}, "references": [{"path": "./tsconfig.web.json"}]}\n',
        "tsconfig.web.json": (
            '{"extends": "./tsconfig.base.json", "compilerOptions": {"paths": {"@/*": ["${configDir}/src/*"]}}}\n'
        ),
        "pristine.toml": 'layers = ["api", "domain"]\n',
        "src/api/dto.ts": "export const dto = 1;\n",
        "src/domain/order.ts": "import { dto } from '@/api/dto';\nexport const order = dto;\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 1
    assert rule_findings(report, "DEP-7") == [(1, "error")]


def _write_tree(root: Path, files: dict[str, str]) -> None:
    for name, text in files.items():
        target = root / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, encoding="utf-8")


def test_layers_exempt_tests_and_contract_enforces_from_subdirectory(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    _write_tree(
        tmp_path,
        {
            "pristine.toml": (
                'layers = ["api", "domain"]\nservice_dirs = ["src/adapters"]\n'
                '[[boundaries]]\nfrom = "src/domain/**"\nforbid = ["src/api/**"]\n'
            ),
            "src/api/dto.ts": "export const dto = 1;\n",
            "src/domain/order.ts": "import { dto } from '../api/dto';\nexport const order = dto;\n",
            "tests/domain/order.test.ts": "import { dto } from '../../src/api/dto';\nexpect(dto).toBe(1);\n",
            "src/adapters/client.py": "import httpx\nCLIENT = httpx\n",
        },
    )
    run_git(tmp_path, "init")
    monkeypatch.chdir(tmp_path / "src")
    assert main(["check", "domain/order.ts", "adapters/client.py", "../tests/domain/order.test.ts", "--json"]) == 1
    findings = json_object(json.loads(capsys.readouterr().out))["findings"]
    assert isinstance(findings, list)
    dep7_paths = [str(json_object(item)["path"]) for item in findings if json_object(item)["check_id"] == "DEP-7"]
    assert "domain/order.ts" in dep7_paths
    assert not any("order.test.ts" in path for path in dep7_paths)
    assert not any(json_object(item)["check_id"] == "STR-6" for item in findings)


def test_flags_transitive_layer_bypass_via_unclassified_module(run_pristine: RunPristine) -> None:
    files = {
        "pristine.toml": 'layers = ["api", "services", "domain"]\n',
        "pkg/__init__.py": "",
        "pkg/api/__init__.py": "",
        "pkg/api/dto.py": "DTO = 1\n",
        "pkg/utils/__init__.py": "",
        "pkg/utils/bridge.py": "from pkg.api.dto import DTO\nBRIDGED = DTO\n",
        "pkg/domain/__init__.py": "",
        "pkg/domain/order.py": "from pkg.utils.bridge import BRIDGED\nVALUE = BRIDGED\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 1
    dep7 = [finding for finding in report["findings"] if finding["check_id"] == "DEP-7"]
    assert [(finding["path"], finding["line"], finding["severity"]) for finding in dep7] == [
        ("pkg/domain/order.py", 1, "error")
    ]
    assert "pkg/domain/order.py -> pkg/utils/bridge.py -> pkg/api/dto.py" in dep7[0]["message"]


def test_enforces_ownership_imports_and_calls_in_python_and_typescript(run_pristine: RunPristine) -> None:
    files = {
        "pristine.toml": (
            "[[ownership]]\n"
            'only_in = ["src/db/**"]\n'
            'imports = ["sqlite3"]\n'
            'calls = ["sqlite3.connect", "create_engine"]\n'
            'reason = "database access belongs in src/db"\n'
            "\n"
            "[[ownership]]\n"
            'only_in = ["src/http/**"]\n'
            'calls = ["fetch"]\n'
        ),
        "src/db/repo.py": "import sqlite3\nCONN = sqlite3.connect(':memory:')\n",
        "src/app.py": "import sqlite3 as sq\nCONN = sq.connect(':memory:')\n",
        "src/http/client.ts": "export const run = () => fetch('/api');\n",
        "src/ui/page.ts": "function fetch(url: string) { return url; }\nexport const load = () => fetch('/api');\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 1
    dep7 = [finding for finding in report["findings"] if finding["check_id"] == "DEP-7"]
    assert sorted((finding["path"], finding["line"], finding["severity"]) for finding in dep7) == [
        ("src/app.py", 1, "error"),
        ("src/app.py", 2, "error"),
        ("src/ui/page.ts", 2, "error"),
    ]


def test_rejects_invalid_ownership_rule(run_pristine: RunPristine) -> None:
    files = {
        "pristine.toml": '[[ownership]]\nonly_in = ["src/db/**"]\n',
        "src/app.py": "value = 1\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 3
    assert report["verification_status"] == "incomplete"
