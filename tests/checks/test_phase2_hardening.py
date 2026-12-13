import json
from pathlib import Path

import pytest

from pristine.cli.main import main
from pristine.project.inspection import inspect_project
from tests.conftest import RunPristine, json_object, rule_findings, run_git


def test_python_test4_and_test7_catch_gaming_assertions(run_pristine: RunPristine) -> None:
    source = (
        "def assert_ok():\n"
        "    pass\n\n"
        "def test_dummy_true():\n"
        "    assert True\n\n"
        "def test_isinstance_obj(x):\n"
        "    assert isinstance(x, object)\n\n"
        "def test_empty_helper():\n"
        "    assert_ok()\n\n"
        "def test_self_eq(x):\n"
        "    assert x == x\n\n"
        "def test_len_gt_neg1(items):\n"
        "    assert len(items) > -1\n"
    )
    _, report = run_pristine({"tests/test_gaming.py": source})
    test4 = [f["line"] for f in report["findings"] if f["check_id"] == "TEST-4"]
    test7 = [(f["line"], f["severity"]) for f in report["findings"] if f["check_id"] == "TEST-7"]
    assert {5, 8} <= set(test4)
    assert {(10, "error"), (13, "warning"), (16, "warning")} <= set(test7)


def test_script_test4_and_test7_catch_test_each_and_anything(run_pristine: RunPristine) -> None:
    source = (
        'import { test, expect } from "vitest";\n'
        'test.each([1, 2])("empty %i", () => {});\n'
        'test("not-literal", () => { expect(1).not.toBe(2); });\n'
        'test("anything", () => { expect(fetchData()).toEqual(expect.anything()); });\n'
        'test("not-falsy", () => { expect(fetchData()).not.toBeFalsy(); });\n'
    )
    _, report = run_pristine({"src/gaming.test.ts": source})
    assert rule_findings(report, "TEST-4") == [(3, "error")]
    assert rule_findings(report, "TEST-7") == [(2, "error"), (4, "warning"), (5, "warning")]


def test_test10_rejects_useless_specs_and_mocker_patch(run_pristine: RunPristine) -> None:
    source = (
        "from unittest.mock import Mock\n"
        "def test_fake_spec(mocker):\n"
        "    a = Mock(spec=object)\n"
        "    b = Mock(spec=dict)\n"
        '    mocker.patch("app.svc.run")\n'
        "    assert a.x == 1 and b.y == 2\n"
    )
    _, report = run_pristine({"tests/test_m.py": source})
    assert rule_findings(report, "TEST-10") == [(3, "warning"), (4, "warning"), (5, "warning")]


def test_test6_and_test3_close_conditional_skip_and_comment_spoof_holes(run_pristine: RunPristine) -> None:
    py_source = (
        "import asyncio\nimport datetime\nimport unittest\nimport pytest\n"
        "# freezegun and sleep\n"
        "@pytest.mark.skipif(1 == 1, reason='nope')\n"
        "def test_taut_skip():\n    assert 1 == 2\n"
        "@unittest.skipUnless(False, 'nope')\n"
        "def test_skip_unless():\n    assert 1 == 2\n"
        "async def test_clock_and_async_sleep():\n"
        "    if True:\n        pytest.skip('nope')\n"
        "    await asyncio.sleep(0.5)\n"
        "    assert datetime.datetime.now().year == 2026\n"
    )
    ts_source = 'import { test, expect } from "vitest";\ntest.runIf(false)("x", () => { expect(1).toBe(2); });\n'
    _, report = run_pristine({"tests/test_skips.py": py_source, "src/skips.test.ts": ts_source})
    test6 = {(f["path"], f["line"]) for f in report["findings"] if f["check_id"] == "TEST-6"}
    test3 = [(f["path"], f["line"]) for f in report["findings"] if f["check_id"] == "TEST-3"]
    assert test6 == {
        ("src/skips.test.ts", 2),
        ("tests/test_skips.py", 6),
        ("tests/test_skips.py", 9),
        ("tests/test_skips.py", 14),
    }
    assert test3 == [("tests/test_skips.py", 15), ("tests/test_skips.py", 16)]


def test_proj_catches_swallowed_gate_and_strictness_escapes(tmp_path: Path) -> None:
    (tmp_path / "Makefile").write_text(
        "dev:\n\ttrue\ncheck:\n\truff check . || true\n\t-ty check src\n\tpristine check src\ncheck-all: check\n"
    )
    (tmp_path / "pyproject.toml").write_text(
        '[project]\nname = "demo"\nversion = "0.1.0"\n[tool.ruff]\nexclude = ["src/**"]\n'
        '[tool.ruff.lint]\nselect = ["ALL"]\n[tool.ty.rules]\ninvalid-assignment = "ignore"\n'
    )
    (tmp_path / "package.json").write_text('{"name":"demo","devDependencies":{"typescript":"^5","eslint":"^9"}}')
    (tmp_path / "tsconfig.json").write_text('{"compilerOptions":{"strict":true,"noImplicitAny":false}}')
    (tmp_path / "eslint.config.mjs").write_text(
        'import tseslint from "typescript-eslint";\nexport default [\n  ...tseslint.configs.strictTypeChecked,\n'
        '  { files: ["**/*.ts"], rules: { "@typescript-eslint/no-explicit-any": "off", "@typescript-eslint/switch-exhaustiveness-check": "error" } },\n];\n'
    )
    (tmp_path / "pristine.toml").write_text('exclude = ["src/**"]\n')
    messages = [f.message for f in inspect_project(tmp_path).findings]
    for needle in (
        "swallows a non-zero exit code",
        "noImplicitAny",
        "Ruff excludes",
        "pristine contract excludes",
        "no-explicit-any",
        "invalid-assignment",
    ):
        assert any(needle in m for m in messages)


def test_proj_catches_biome_broad_ignore(tmp_path: Path) -> None:
    (tmp_path / "package.json").write_text(
        '{"name":"demo","devDependencies":{"typescript":"^5","@biomejs/biome":"^2"}}'
    )
    (tmp_path / "tsconfig.json").write_text('{"compilerOptions":{"strict":true}}')
    (tmp_path / "biome.json").write_text('{"files":{"ignore":["src/**"]},"linter":{"rules":{"recommended":true}}}')
    assert any("Biome ignores source directories broadly" in f.message for f in inspect_project(tmp_path).findings)


def test_changed_preserves_test9_reachability_when_tests_untouched(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    run_git(tmp_path, "init")
    run_git(tmp_path, "config", "user.email", "t@example.com")
    run_git(tmp_path, "config", "user.name", "T")
    (tmp_path / "tests").mkdir()
    (tmp_path / "tests" / "test_ok.py").write_text("def test_ok():\n    assert 1 + 1 == 2\n")
    run_git(tmp_path, "add", ".")
    run_git(tmp_path, "commit", "-m", "init")
    (tmp_path / "orphan.py").write_text("".join(f"V_{i} = {i}\n" for i in range(25)))
    monkeypatch.chdir(tmp_path)
    assert main(["check", "--changed", "--json"]) == 0
    doc = json_object(json.loads(capsys.readouterr().out))
    findings = doc["findings"]
    assert isinstance(findings, list)
    assert any(json_object(f)["check_id"] == "TEST-9" and json_object(f)["path"] == "orphan.py" for f in findings)
