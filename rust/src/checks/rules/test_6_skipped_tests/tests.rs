use super::*;
use crate::checks::testing::suite_b::test_support::{lines, parse};

const RUST_SKIPS: &str = concat!(
    "#[ignore]\n",
    "fn helper() {}\n",
    "#[test]\n",
    "#[ignore]\n",
    "fn skipped() {}\n",
    "#[tokio::test]\n",
    "#[ignore = \"later\"]\n",
    "async fn async_skipped() {}\n",
    "#[async_std::test]\n",
    "#[ignore]\n",
    "async fn async_std_skipped() {}\n",
    "#[rstest]\n",
    "#[ignore]\n",
    "fn rstest_skipped() {}\n",
    "#[sqlx::test]\n",
    "#[ignore]\n",
    "async fn sqlx_skipped() {}\n",
    "#[cfg(test)]\n",
    "#[ignore]\n",
    "fn cfg_helper_not_a_test() {}\n",
    "#[test]\n",
    "fn runs() {}\n",
);

#[test]
fn flags_unconditional_python_skips_and_allows_conditional_skipif() {
    let source = concat!(
        "import sys\n",
        "import pytest\n",
        "@pytest.mark.skip(reason='later')\n",
        "def test_skipped() -> None:\n",
        "    assert 1 == 2\n",
        "def test_inline_skip() -> None:\n",
        "    pytest.skip('broken')\n",
        "@pytest.mark.skipif(sys.platform == 'win32', reason='posix only')\n",
        "def test_conditional() -> None:\n",
        "    if sys.platform == 'win32':\n",
        "        pytest.skip('posix only')\n",
        "    assert len('ok') == 2\n",
    );
    let parsed = parse("tests/test_skips.py", source, Language::Python);
    assert_eq!(lines(&run(&parsed)), [(3, "error"), (7, "error")]);
}

#[test]
fn flags_typescript_skipped_todo_and_focused_tests() {
    let source = concat!(
        "import { describe, it, test, expect } from 'vitest';\n",
        "test.skip('broken', () => { expect(1).toBe(2); });\n",
        "it.todo('later');\n",
        "describe.skip('suite', () => { it('inner', () => { expect(1).toBe(2); }); });\n",
        "test.only('focused', () => { expect(2).toBe(2); });\n",
        "test('conditional skip', () => {\n",
        "  if (!process.env.CI) test.skip();\n",
        "  expect(2 + 2).toBe(4);\n",
        "});\n",
    );
    let parsed = parse("tests/sample.test.ts", source, Language::TypeScript);
    let findings = run(&parsed);
    assert_eq!(
        lines(&findings),
        [(2, "error"), (3, "error"), (4, "error"), (5, "error")]
    );
    assert_eq!(
        findings[3].message,
        "focused test 'test.only(...)'; remove focus markers so the rest of the test suite is not skipped"
    );
}

#[test]
fn flags_pytestmark_xfail_and_fixture_skips_with_exact_messages() {
    let source = concat!(
        "import pytest\n",
        "pytestmark = [pytest.mark.skip, pytest.mark.xfail(reason='known')]\n",
        "@pytest.mark.skipif(condition=True, reason='kw')\n",
        "def test_kw() -> None:\n",
        "    assert 1 == 1\n",
        "@pytest.mark.xfail(strict=True)\n",
        "def test_strict() -> None:\n",
        "    assert 1 == 1\n",
        "@pytest.fixture\n",
        "def client() -> None:\n",
        "    if True:\n",
        "        pytest.skip('disabled fixture')\n",
    );
    let parsed = parse("tests/test_marks.py", source, Language::Python);
    let findings = run(&parsed);
    assert_eq!(
        lines(&findings),
        [(3, "error"), (2, "error"), (2, "error"), (12, "error")]
    );
    assert_eq!(
        findings[1].message,
        "module-level pytestmark 'pytest.mark.skip'; fix the test or remove it instead of skipping it silently"
    );
    assert_eq!(
        findings[2].message,
        "module-level non-strict 'pytest.mark.xfail'; pass strict=True so an unexpected pass fails instead of acting as a silent skip"
    );
}

#[test]
fn resolves_concurrent_modifiers_and_constant_branches() {
    let source = concat!(
        "import { test, expect } from 'vitest';\n",
        "test.concurrent.only('a', () => { expect(1).toBe(1); });\n",
        "test.concurrent.skip('b', () => { expect(1).toBe(1); });\n",
        "test.skipIf(true)('c', () => { expect(1).toBe(1); });\n",
        "test.skipIf(process.env.CI)('d', () => { expect(1).toBe(1); });\n",
        "test.runIf(1 !== 1)('e', () => { expect(1).toBe(1); });\n",
    );
    let parsed = parse("tests/extra.test.ts", source, Language::TypeScript);
    assert_eq!(
        lines(&run(&parsed)),
        [(2, "error"), (3, "error"), (4, "error"), (6, "error")]
    );
}

#[test]
fn ignores_shadowed_script_globals() {
    let source = concat!(
        "function fit(x) { return x; }\n",
        "const test = { skip: () => {} };\n",
        "fit(1);\n",
        "test.skip();\n",
    );
    let parsed = parse("tests/shadow.test.mjs", source, Language::JavaScript);
    assert!(run(&parsed).is_empty());
}

#[test]
fn flags_rust_ignore_only_when_attached_to_tests() {
    let parsed = parse("src/lib.rs", RUST_SKIPS, Language::Rust);
    let findings = run(&parsed);
    assert_eq!(
        lines(&findings),
        [(4, "error"), (7, "error"), (10, "error"), (13, "error"), (16, "error")]
    );
    assert_eq!(
        findings[0].message,
        "skipped test '#[ignore]'; fix the test or remove it instead of skipping it silently"
    );
}
