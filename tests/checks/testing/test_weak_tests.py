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


def test_allows_same_module_and_private_assertion_helpers(run_pristine: RunPristine) -> None:
    python_source = (
        "import pytest\n"
        "@pytest.fixture\n"
        "def test_server_settings() -> int:\n"
        "    return 1\n"
        "def _verify_result(value: int) -> None:\n"
        "    assert value == 2\n"
        "def test_delegates() -> None:\n"
        "    _verify_result(2)\n"
    )
    ts_source = (
        "import { test, expect } from 'vitest';\n"
        "const runCheck = (value: number): void => { expect(value).toBe(2); };\n"
        "const waitFor = async (fn: () => void): Promise<void> => { fn(); };\n"
        "test('delegates', () => { runCheck(2); });\n"
        "test('waitFor and soft expect', async () => { await waitFor(() => { expect.soft(2).toBe(2); }); });\n"
    )
    exit_code, report = run_pristine({"tests/test_helpers.py": python_source, "tests/helpers.test.ts": ts_source})
    assert exit_code == 0
    assert rule_findings(report, "TEST-7") == []


def test_sut_verify_and_check_calls_do_not_bypass_missing_assertions(run_pristine: RunPristine) -> None:
    python_source = (
        "from app.auth import check_health, verify_token\n"
        "def test_no_real_assert() -> None:\n"
        "    verify_token('abc')\n"
        "    check_health()\n"
    )
    ts_source = (
        "import { test } from 'vitest';\n"
        "import { checkHealth, verifyToken } from '../auth';\n"
        "test('no real assert', () => {\n"
        "  verifyToken('abc');\n"
        "  checkHealth();\n"
        "});\n"
    )
    exit_code, report = run_pristine({"tests/test_sut.py": python_source, "tests/sut.test.ts": ts_source})
    assert exit_code == 1
    assert len(rule_findings(report, "TEST-7")) == 2


def test_scopes_python_tests_supports_self_helpers_and_vitest_expect_element(run_pristine: RunPristine) -> None:
    py_source = (
        "def testdata_path() -> str:\n"
        "    return '/tmp/data'\n"
        "class FakeClient:\n"
        "    def test_connection(self) -> bool:\n"
        "        return True\n"
        "def test_outer() -> None:\n"
        "    def test_nested() -> int:\n"
        "        return 1\n"
        "    assert test_nested() == 1\n"
        "class TestOrders:\n"
        "    def _check_total(self, val: int) -> None:\n"
        "        assert val == 10\n"
        "    def test_uses_helper(self) -> None:\n"
        "        self._check_total(10)\n"
        "    def test_empty_method(self) -> None:\n"
        "        testdata_path()\n"
    )
    ts_source = (
        "import { test, expect } from 'vitest';\n"
        "test('browser', async () => { await expect.element(document.body).toBeVisible(); });\n"
    )
    exit_code, report = run_pristine({"tests/test_scoped.py": py_source, "tests/browser.test.ts": ts_source})
    assert exit_code == 1
    assert [(f["path"], f["line"], f["severity"]) for f in report["findings"] if f["check_id"] == "TEST-7"] == [
        ("tests/test_scoped.py", 15, "error")
    ]
