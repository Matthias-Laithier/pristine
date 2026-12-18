use super::run;
use crate::checks::testing::suite_b::test_support::{lines, parse};
use crate::syntax::Language;

const PY_QUALITY: &str = r#"def compute(x: int) -> int:
    return x + 1
def test_no_assertions() -> None:
    compute(1)
def test_only_not_none() -> None:
    result = compute(1)
    assert result is not None
"#;
const TS_QUALITY: &str = r#"import { test, expect } from 'vitest';
const work = (value: number) => value + 1;
test('empty', () => {
  work(1);
});
test('weak', () => {
  const result = work(1);
  expect(result).toBeDefined();
});
"#;
const PY_HELPERS: &str = r#"import pytest
@pytest.fixture
def test_server_settings() -> int:
    return 1
def _verify_result(value: int) -> None:
    assert value == 2
def test_delegates() -> None:
    _verify_result(2)
"#;
const TS_HELPERS: &str = r#"import { test, expect } from 'vitest';
const runCheck = (value: number): void => { expect(value).toBe(2); };
const waitFor = async (fn: () => void): Promise<void> => { fn(); };
test('delegates', () => { runCheck(2); });
test('waitFor and soft expect', async () => { await waitFor(() => { expect.soft(2).toBe(2); }); });
test('browser', async () => { await expect.element(document.body).toBeVisible(); });
"#;
const PY_WEAK: &str = r#"import pytest
def test_mock_only(client) -> None:
    client.send()
    client.send.assert_called_once()
def test_mock_and_value(client) -> None:
    res = client.send()
    client.send.assert_called_once()
    assert res == 200
def test_if_guarded(flag: bool) -> None:
    if flag:
        assert 1 == 1
def test_loop_guarded(items: list[int]) -> None:
    for item in items:
        assert item > 0
def test_raises(flag: bool) -> None:
    with pytest.raises(ValueError):
        raise ValueError('bad')
def test_top_level_plus_loop(items: list[int]) -> None:
    assert len(items) > 0
    for item in items:
        assert item > 0
"#;
const TS_WEAK: &str = r#"import { test, expect } from 'vitest';
test('mock only', () => {
  send();
  expect(send).toBeCalledWith('a');
});
test('if guarded', () => {
  if (ready) { expect(1).toBe(1); }
});
test('loop guarded', () => {
  for (const x of items) { expect(x).toBeGreaterThan(0); }
});
"#;
const PY_SCOPED: &str = r#"def testdata_path() -> str:
    return '/tmp/data'
class FakeClient:
    def test_connection(self) -> bool:
        return True
def test_outer() -> None:
    def test_nested() -> int:
        return 1
    assert test_nested() == 1
class TestOrders:
    def _check_total(self, val: int) -> None:
        assert val == 10
    def test_uses_helper(self) -> None:
        self._check_total(10)
    def test_empty_method(self) -> None:
        testdata_path()
def test_static_loop() -> None:
    for item in [1]:
        assert item == 1
"#;
const RUST_SCOPED: &str = r#"#[test]
#[should_panic]
fn expected_panic() { work(); }
#[test]
fn result() -> Result<(), Error> { work()?; Ok(()) }
#[test]
fn empty() {}
#[test]
fn asserted() { assert!(true); }
"#;

fn checked(path: &str, source: &str, language: Language) -> Vec<(usize, &'static str)> {
    lines(&run(&parse(path, source, language)))
}

#[test]
fn flags_assertion_free_and_existence_only_tests() {
    assert_eq!(
        checked("test_quality.py", PY_QUALITY, Language::Python),
        [(3, "error"), (5, "warning")]
    );
    let python = run(&parse("test_quality.py", PY_QUALITY, Language::Python));
    assert!(python[0].message.contains("has no assertions"));
    assert_eq!(
        checked("quality.test.ts", TS_QUALITY, Language::TypeScript),
        [(3, "error"), (6, "warning")]
    );
}

#[test]
fn allows_local_assertion_helpers_and_expect_element() {
    assert!(run(&parse("test_helpers.py", PY_HELPERS, Language::Python)).is_empty());
    assert!(run(&parse("helpers.test.ts", TS_HELPERS, Language::TypeScript)).is_empty());
}

#[test]
fn flags_mock_only_and_guarded_assertions() {
    assert_eq!(
        checked("test_weak_more.py", PY_WEAK, Language::Python),
        [(2, "warning"), (9, "warning"), (12, "warning")]
    );
    assert_eq!(
        checked("weak_more.test.ts", TS_WEAK, Language::TypeScript),
        [(2, "warning"), (6, "warning"), (9, "warning")]
    );
}

#[test]
fn scopes_class_helpers_and_ignores_nonempty_static_loops() {
    assert_eq!(checked("test_scoped.py", PY_SCOPED, Language::Python), [(15, "error")]);
}

#[test]
fn flags_assertion_free_rust_tests_for_every_test_attribute() {
    for attribute in ["#[test]", "#[tokio::test]", "#[async_std::test]", "#[rstest]"] {
        let source = format!("{attribute}\nfn empty() {{ let x = 1 + 1; }}\nfn helper() {{}}\n");
        let findings = run(&parse("src/lib.rs", &source, Language::Rust));
        assert_eq!(lines(&findings), [(2, "error")], "{attribute}");
        assert!(findings[0].message.starts_with("test 'empty' has no assertions; "));
    }
}

#[test]
fn scopes_rust_assertions_and_exempts_panics_and_results() {
    assert_eq!(checked("src/lib.rs", RUST_SCOPED, Language::Rust), [(7, "error")]);
    let bodies = [
        "assert!(value);",
        "assert_eq!(value, 1);",
        "assert_ne!(value, 1);",
        "debug_assert!(value);",
        "debug_assert_eq!(value, 1);",
        "debug_assert_ne!(value, 1);",
        "matches!(value, Some(_));",
        "panic!(\"failed\");",
        "unreachable!();",
        "value.expect(\"ready\");",
        "value.unwrap();",
        "assert_helper();",
        "check_helper();",
        "verify_helper();",
        "expect_helper();",
    ];
    for body in bodies {
        let source = format!("#[test]\nfn evidence() {{ {body} }}\n");
        assert!(run(&parse("src/lib.rs", &source, Language::Rust)).is_empty(), "{body}");
    }
    assert!(run(&parse("tests/helpers.rs", "fn helper() {}\n", Language::Rust)).is_empty());
}
