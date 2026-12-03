from tests.conftest import RunPristine, rule_findings


def test_flags_unconditional_python_skips_and_allows_conditional_skipif(run_pristine: RunPristine) -> None:
    source = (
        "import sys\n"
        "import pytest\n"
        "@pytest.mark.skip(reason='later')\n"
        "def test_skipped() -> None:\n"
        "    assert 1 == 2\n"
        "def test_inline_skip() -> None:\n"
        "    pytest.skip('broken')\n"
        "@pytest.mark.skipif(sys.platform == 'win32', reason='posix only')\n"
        "def test_conditional() -> None:\n"
        "    if sys.platform == 'win32':\n"
        "        pytest.skip('posix only')\n"
        "    assert len('ok') == 2\n"
    )
    exit_code, report = run_pristine({"tests/test_skips.py": source})
    assert exit_code == 1
    assert rule_findings(report, "TEST-6") == [(3, "error"), (7, "error")]


def test_flags_typescript_skipped_and_todo_tests(run_pristine: RunPristine) -> None:
    source = (
        "import { describe, it, test, expect } from 'vitest';\n"
        "test.skip('broken', () => { expect(1).toBe(2); });\n"
        "it.todo('later');\n"
        "describe.skip('suite', () => { it('inner', () => { expect(1).toBe(2); }); });\n"
        "test('real', () => { expect(2 + 2).toBe(4); });\n"
    )
    exit_code, report = run_pristine({"tests/sample.test.ts": source})
    assert exit_code == 1
    assert rule_findings(report, "TEST-6") == [(2, "error"), (3, "error"), (4, "error")]
