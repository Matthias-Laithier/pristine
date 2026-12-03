from pathlib import Path

import pytest

from pristine.checks.composition.architecture.coupling_budgets import CHECK_ID, check_coupling_budgets
from pristine.reports.findings import Finding, Severity


def _build_and_check_coupling(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, tree: dict[str, str], only: list[str] | None = None
) -> list[Finding]:
    tmp_path.mkdir(parents=True, exist_ok=True)
    monkeypatch.chdir(tmp_path)
    for name, source in tree.items():
        location = tmp_path / name
        location.parent.mkdir(parents=True, exist_ok=True)
        location.write_text(source, encoding="utf-8")
    return check_coupling_budgets(sorted(tree) if only is None else only)


def _fan_out_tree(count: int, filename: str = "src/orchestrator.ts") -> dict[str, str]:
    files = {f"src/m{index}.ts": f"export const v{index} = {index};\n" for index in range(count)}
    imports = "\n".join(f"import {{ v{index} }} from './m{index}';" for index in range(count))
    total = " + ".join(f"v{index}" for index in range(count))
    files[filename] = f"{imports}\nexport const total = {total};\n"
    return files


def test_fan_out_thresholds_allow_12_warn_13_and_error_21(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    assert _build_and_check_coupling(tmp_path / "ok", monkeypatch, _fan_out_tree(12)) == []

    warn_findings = _build_and_check_coupling(tmp_path / "warn", monkeypatch, _fan_out_tree(13))
    assert len(warn_findings) == 1
    assert warn_findings[0].check_id == CHECK_ID
    assert warn_findings[0].severity == Severity.WARNING
    assert warn_findings[0].path == "src/orchestrator.ts"
    assert "imports 13 internal modules (target 12, hard limit 20)" in warn_findings[0].message

    error_findings = _build_and_check_coupling(tmp_path / "err", monkeypatch, _fan_out_tree(21))
    assert len(error_findings) == 1
    assert error_findings[0].severity == Severity.ERROR
    assert "imports 21 internal modules (target 12, hard limit 20)" in error_findings[0].message


def test_flags_python_fan_out_over_target(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files: dict[str, str] = {"pkg/__init__.py": ""}
    for index in range(13):
        files[f"pkg/mod_{index}.py"] = f"V{index} = {index}\n"
    imports = "\n".join(f"from pkg.mod_{index} import V{index}" for index in range(13))
    total = " + ".join(f"V{index}" for index in range(13))
    files["pkg/orchestrator.py"] = f"{imports}\nTOTAL = {total}\n"
    findings = _build_and_check_coupling(tmp_path, monkeypatch, files)
    assert len(findings) == 1
    assert findings[0].path == "pkg/orchestrator.py"
    assert findings[0].severity == Severity.WARNING
    assert "imports 13 internal modules (target 12, hard limit 20)" in findings[0].message


def test_flags_unstable_hub_and_allows_stable_hub_and_leaf(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    unstable: dict[str, str] = {f"src/d{index}.ts": f"export const d{index} = {index};\n" for index in range(5)}
    dep_imports = "\n".join(f"import {{ d{index} }} from './d{index}';" for index in range(5))
    unstable["src/hub.ts"] = f"{dep_imports}\nexport const hub = d0 + d1 + d2 + d3 + d4;\n"
    for index in range(8):
        unstable[f"src/c{index}.ts"] = f"import {{ hub }} from './hub';\nexport const c{index} = hub;\n"

    findings = _build_and_check_coupling(tmp_path / "unstable", monkeypatch, unstable)
    assert len(findings) == 1
    assert findings[0].path == "src/hub.ts"
    assert findings[0].severity == Severity.WARNING
    assert "unstable hub (8 importers, 5 internal imports)" in findings[0].message

    stable = dict(unstable)
    stable["src/c8.ts"] = "import { hub } from './hub';\nexport const c8 = hub;\n"
    stable["src/c9.ts"] = "import { hub } from './hub';\nexport const c9 = hub;\n"
    assert _build_and_check_coupling(tmp_path / "stable", monkeypatch, stable) == []

    leaf: dict[str, str] = {f"src/d{index}.ts": f"export const d{index} = {index};\n" for index in range(4)}
    leaf_imports = "\n".join(f"import {{ d{index} }} from './d{index}';" for index in range(4))
    leaf["src/contract.ts"] = f"{leaf_imports}\nexport const contract = d0 + d1 + d2 + d3;\n"
    for index in range(10):
        leaf[f"src/c{index}.ts"] = f"import {{ contract }} from './contract';\nexport const c{index} = contract;\n"
    assert _build_and_check_coupling(tmp_path / "leaf", monkeypatch, leaf) == []


def test_skips_composition_roots_pure_barrels_and_tests(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {f"src/m{index}.ts": f"export const v{index} = {index};\n" for index in range(15)}
    exports = "\n".join(f"export {{ v{index} }} from './m{index}';" for index in range(15))
    imports = "\n".join(f"import {{ v{index} }} from './m{index}';" for index in range(15))
    files["src/index.ts"] = f"{exports}\n"
    files["src/router.ts"] = f"{imports}\nexport const r = v0;\n"
    files["src/App.tsx"] = f"{imports}\nexport const App = () => v0;\n"
    files["tests/all.test.ts"] = (
        "\n".join(f"import {{ v{index} }} from '../src/m{index}';" for index in range(15)) + "\nexport const ok = v0;\n"
    )
    assert _build_and_check_coupling(tmp_path, monkeypatch, files) == []


def test_excludes_intra_package_siblings_in_nested_feature_dir_and_respects_checked_subset(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files: dict[str, str] = {f"src/shared/s{index}.ts": f"export const s{index} = {index};\n" for index in range(9)}
    for index in range(4):
        files[f"src/features/billing/h{index}.ts"] = f"export const h{index} = {index};\n"
    ext_imports = "\n".join(f"import {{ s{index} }} from '../../shared/s{index}';" for index in range(9))
    local_imports = "\n".join(f"import {{ h{index} }} from './h{index}';" for index in range(4))
    files["src/features/billing/service.ts"] = f"{ext_imports}\n{local_imports}\nexport const run = s0 + h0;\n"
    assert _build_and_check_coupling(tmp_path / "nested", monkeypatch, files) == []

    over_budget = _fan_out_tree(14)
    assert _build_and_check_coupling(tmp_path / "subset", monkeypatch, over_budget, only=["src/m0.ts"]) == []
