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
        "test.only('focused', () => { expect(2).toBe(2); });\n"
        "test('conditional skip', () => {\n"
        "  if (!process.env.CI) test.skip();\n"
        "  expect(2 + 2).toBe(4);\n"
        "});\n"
    )
    exit_code, report = run_pristine({"tests/sample.test.ts": source})
    assert exit_code == 1
    assert rule_findings(report, "TEST-6") == [(2, "error"), (3, "error"), (4, "error"), (5, "error")]


def test_flags_pytestmark_skipif_true_and_fixture_skip(run_pristine: RunPristine) -> None:
    source = (
        "import pytest\n"
        "pytestmark = pytest.mark.skip(reason='all skipped')\n"
        "@pytest.mark.skipif(True, reason='always')\n"
        "def test_always() -> None:\n"
        "    assert 1 == 1\n"
        "@pytest.fixture\n"
        "def client() -> None:\n"
        "    pytest.skip('disabled fixture')\n"
    )
    exit_code, report = run_pristine({"tests/test_marks.py": source})
    assert exit_code == 1
    assert rule_findings(report, "TEST-6") == [(2, "error"), (3, "error"), (8, "error")]


def test_handles_shadowed_globals_concurrent_skipif_mjs_and_python_mark_variants(run_pristine: RunPristine) -> None:
    py_source = (
        "import pytest\n"
        "pytestmark = [pytest.mark.skip, pytest.mark.skipif(True, reason='always')]\n"
        "@pytest.mark.skipif(condition=True, reason='kw')\n"
        "def test_kw() -> None:\n"
        "    assert 1 == 1\n"
    )
    mjs_source = "function fit(x) { return x; }\nconst test = { skip: () => {} };\nfit(1);\ntest.skip();\n"
    ts_source = (
        "import { test, expect } from 'vitest';\n"
        "test.concurrent.only('a', () => { expect(1).toBe(1); });\n"
        "test.concurrent.skip('b', () => { expect(1).toBe(1); });\n"
        "test.skipIf(true)('c', () => { expect(1).toBe(1); });\n"
        "test.skipIf(process.env.CI)('d', () => { expect(1).toBe(1); });\n"
    )
    exit_code, report = run_pristine(
        {"tests/test_more.py": py_source, "tests/shadow.test.mjs": mjs_source, "tests/extra.test.ts": ts_source}
    )
    assert exit_code == 1
    found = [(f["path"], f["line"]) for f in report["findings"] if f["check_id"] == "TEST-6"]
    assert found == [
        ("tests/extra.test.ts", 2),
        ("tests/extra.test.ts", 3),
        ("tests/extra.test.ts", 4),
        ("tests/test_more.py", 2),
        ("tests/test_more.py", 2),
        ("tests/test_more.py", 3),
    ]


def test_flags_non_strict_xfail_and_allows_strict_true(run_pristine: RunPristine) -> None:
    source = (
        "import pytest\n"
        "pytestmark = pytest.mark.xfail(reason='module stealth skip')\n"
        "@pytest.mark.xfail\n"
        "def test_bare_xfail() -> None:\n"
        "    assert 1 == 2\n"
        "@pytest.mark.xfail(reason='known bug')\n"
        "def test_call_xfail() -> None:\n"
        "    assert 1 == 2\n"
        "@pytest.mark.xfail(strict=False)\n"
        "def test_explicit_false_xfail() -> None:\n"
        "    assert 1 == 2\n"
        "@pytest.mark.xfail(strict=True)\n"
        "def test_strict_xfail() -> None:\n"
        "    assert 1 == 2\n"
        "@pytest.mark.xfail(reason='tracked', strict=True)\n"
        "def test_strict_with_reason() -> None:\n"
        "    assert 1 == 2\n"
    )
    exit_code, report = run_pristine({"tests/test_xfails.py": source})
    assert exit_code == 1
    assert rule_findings(report, "TEST-6") == [(2, "error"), (3, "error"), (6, "error"), (9, "error")]
