from tests.conftest import RunPristine, rule_findings


def test_flags_assertion_free_and_existence_only_python_tests(run_pristine: RunPristine) -> None:
    source = (
        "def compute(x: int) -> int:\n"
        "    return x + 1\n"
        "def test_no_assertions() -> None:\n"
        "    compute(1)\n"
        "def test_only_not_none() -> None:\n"
        "    result = compute(1)\n"
        "    assert result is not None\n"
        "def test_real_assertion() -> None:\n"
        "    assert compute(1) == 2\n"
    )
    exit_code, report = run_pristine({"tests/test_quality.py": source})
    assert exit_code == 1
    assert rule_findings(report, "TEST-7") == [(3, "error"), (5, "warning")]


def test_flags_assertion_free_and_existence_only_typescript_tests(run_pristine: RunPristine) -> None:
    source = (
        "import { test, expect } from 'vitest';\n"
        "const work = (value: number) => value + 1;\n"
        "test('empty', () => {\n"
        "  work(1);\n"
        "});\n"
        "test('weak', () => {\n"
        "  const result = work(1);\n"
        "  expect(result).toBeDefined();\n"
        "});\n"
        "test('strong', () => {\n"
        "  expect(work(1)).toBe(2);\n"
        "});\n"
    )
    exit_code, report = run_pristine({"tests/quality.test.ts": source})
    assert exit_code == 1
    assert rule_findings(report, "TEST-7") == [(3, "error"), (6, "warning")]
