from pathlib import Path

import pytest

from pristine.checks.composition.contract_boundaries.check import CHECK_ID, check_contract_boundaries
from pristine.reports.findings import Finding, Severity


def _run_contract(tmp_path: Path, monkeypatch: pytest.MonkeyPatch, files: dict[str, str]) -> list[Finding]:
    tmp_path.mkdir(parents=True, exist_ok=True)
    monkeypatch.chdir(tmp_path)
    for rel, content in files.items():
        target = tmp_path / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
    code_paths = [p for p in sorted(files) if p.endswith((".py", ".ts", ".tsx", ".js", ".jsx"))]
    return check_contract_boundaries(code_paths)


def test_ignores_commented_js_import_aliases_in_ownership_checks(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "pristine.toml": '[[ownership]]\nonly_in = ["src/http/**"]\ncalls = ["fetch"]\n',
        "src/ui/page.ts": (
            "// import { fetch as f } from './http';\n"
            "/* import { fetch as g } from './http'; */\n"
            "const f = (x: string) => x;\n"
            "const g = (x: string) => x;\n"
            "export const out = f('a') + g('b');\n"
        ),
    }
    assert _run_contract(tmp_path, monkeypatch, files) == []


def test_memoized_transitive_layer_violation_reports_multiple_sources(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "pristine.toml": 'layers = ["api", "domain"]\n',
        "pkg/__init__.py": "",
        "pkg/api/__init__.py": "",
        "pkg/api/dto.py": "DTO = 1\n",
        "pkg/utils/__init__.py": "",
        "pkg/utils/bridge.py": "from pkg.api.dto import DTO\nVAL = DTO\n",
        "pkg/domain/__init__.py": "",
        "pkg/domain/a.py": "from pkg.utils.bridge import VAL\nA = VAL\n",
        "pkg/domain/b.py": "from pkg.utils.bridge import VAL\nB = VAL\n",
    }
    findings = _run_contract(tmp_path, monkeypatch, files)
    assert [(f.path, f.line, f.check_id, f.severity) for f in findings] == [
        ("pkg/domain/a.py", 1, CHECK_ID, Severity.ERROR),
        ("pkg/domain/b.py", 1, CHECK_ID, Severity.ERROR),
    ]
