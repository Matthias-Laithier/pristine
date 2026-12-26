use super::run;
use crate::checks::testing::suite_b::test_support::{lines, parse};
use crate::syntax::Language;

const PYTHON_UNSPECCED: &str = r#"from unittest.mock import AsyncMock, MagicMock, Mock, patch
import unittest.mock as um


@patch("app.service.send")
def test_unspecced(mock_send) -> None:
a = Mock()
b = MagicMock(return_value=1)
c = AsyncMock()
d = um.Mock(spec=None)
with patch("app.db.connect", return_value=None):
    with patch.object(Service, "fetch"):
        assert a and b and c and d and mock_send
"#;

const PYTHON_ALLOWED: &str = r#"import os
from unittest.mock import AsyncMock, MagicMock, Mock, patch


class Service:
def fetch(self) -> int:
    return 1


def fake_fetch() -> int:
return 2


def test_specced() -> None:
a = Mock(spec=Service)
b = MagicMock(spec_set=Service)
c = AsyncMock(wraps=fake_fetch)
with patch("app.service.send", autospec=True):
    with patch("app.service.other", fake_fetch):
        with patch("os.scandir", wraps=os.scandir):
            with patch.object(Service, "fetch", fake_fetch):
                with patch.dict(os.environ, {"A": "1"}):
                    assert a and b and c
"#;

const RUST_INLINE: &str = r#"#[cfg(test)]
mod tests {
    use mockall::{automock, mock};
    #[automock]
    trait InternalService { fn run(&self); fn stop(&self); fn start(&self); fn close(&self); }
    mock! { pub InternalRepository { fn load(&self); } }
    mock! { pub HttpClient { fn send(&self); } }
    #[tokio::test]
    async fn heavy() {
        let mut service = MockInternalService::new();
        service.expect_run().times(1).returning(|| ());
        service.expect_run().times(1).returning(|| ());
        service.expect_run().times(1).returning(|| ());
        service.expect_run().times(1).returning(|| ());
    }
}
"#;

fn rust_source(header: &str, body: &str) -> String {
    format!("use mockall::mock;\n{header} {{\n    let mut repo = MockRepo::new();\n{body}}}\n")
}

fn rust_expectations(names: &[&str], timed: bool) -> String {
    names
        .iter()
        .map(|name| {
            let call = format!("repo.expect_{name}()");
            if timed {
                format!("    {call}.times(1).returning(|| ());\n")
            } else {
                format!("    {call}.returning(|| ());\n")
            }
        })
        .collect()
}

#[test]
fn flags_unspecced_python_mocks_and_patches() {
    let parsed = parse("tests/test_mocks.py", PYTHON_UNSPECCED, Language::Python);
    let expected = [5, 7, 8, 9, 10, 11, 12].map(|line| (line, "warning"));
    assert_eq!(lines(&run(&parsed)), expected);
    let aliased = "from unittest.mock import MagicMock as M, patch as p\ndef test_a():\n    m = M()\n    with p(\"pkg.fetch\"):\n        assert m\n";
    assert_eq!(
        lines(&run(&parse("tests/test_alias.py", aliased, Language::Python))),
        [(3, "warning"), (4, "warning")]
    );
}

#[test]
fn allows_specced_wrapped_and_concrete_python_mocks() {
    assert!(run(&parse("tests/test_good_mocks.py", PYTHON_ALLOWED, Language::Python)).is_empty());
    assert!(run(&parse("app/service.py", PYTHON_UNSPECCED, Language::Python)).is_empty());
}

#[test]
fn flags_internal_script_mocks_and_allows_external_packages() {
    let source = concat!(
        "import { vi } from \"vitest\";\n\n",
        "vi.mock(\"./auth\");\n",
        "vi.doMock(\"../db/client\");\n",
        "jest.mock(\"@/lib/api\");\n",
        "jest.unstable_mockModule(\"~/utils/format\");\n",
        "vi.mock(\"src/services/orders\");\n",
        "vi.mock(\"axios\");\n",
        "jest.mock(\"node:fs\");\n",
        "vi.mock(\"@aws-sdk/client-s3\");\n",
    );
    let findings = run(&parse("tests/orders.test.ts", source, Language::TypeScript));
    assert_eq!(
        lines(&findings),
        [
            (3, "warning"),
            (4, "warning"),
            (5, "warning"),
            (6, "warning"),
            (7, "warning")
        ]
    );
    assert!(
        findings[0]
            .message
            .contains("internal module mock 'vi.mock(\"./auth\")'")
    );
    assert!(run(&parse("src/orders.ts", source, Language::TypeScript)).is_empty());
}

#[test]
fn allows_static_assets_and_shadowed_mock_globals() {
    let assets = concat!(
        "import { vi } from \"vitest\";\n",
        "vi.mock(\"./globals.css\", () => ({}));\n",
        "vi.mock(\"./theme.module.scss\", () => ({}));\n",
        "jest.mock(\"../assets/logo.svg\", () => \"logo\");\n",
        "vi.mock(\"@/images/hero.png\", () => \"hero\");\n",
        "vi.mock(\"./fonts/inter.woff2\", () => \"\");\n",
        "vi.mock(\"./fixtures/users.json\", () => ({ default: [] }));\n",
        "vi.mock(\"./globals.css?raw\", () => \"\");\n",
    );
    assert!(run(&parse("tests/app.test.tsx", assets, Language::Tsx)).is_empty());
    let shadowed = "const vi = { mock: () => {} };\nvi.mock(\"./auth\");\n";
    assert!(run(&parse("tests/shadow.test.ts", shadowed, Language::TypeScript)).is_empty());
}

#[test]
fn flags_four_distinct_rust_expectations_but_not_production_code() {
    let body = rust_expectations(&["load", "save", "delete", "find"], false);
    let source = rust_source("#[test]\nfn heavy()", &body);
    let findings = run(&parse("tests/heavy.rs", &source, Language::Rust));
    assert_eq!(lines(&findings), [(3, "warning")]);
    assert!(findings[0].message.contains("heavy mock setup"));
    let production = source.replace("#[test]\n", "");
    assert!(run(&parse("src/heavy.rs", &production, Language::Rust)).is_empty());
}

#[test]
fn allows_small_rust_boundary_mocks_and_result_expectations() {
    let body = rust_expectations(&["send", "close"], false);
    let source = rust_source("#[test]\nfn boundary()", &body);
    assert!(run(&parse("tests/boundary.rs", &source, Language::Rust)).is_empty());
    let results = rust_expectations(&["err", "err", "err", "err"], false);
    let source = rust_source("#[test]\nfn results()", &results);
    assert!(run(&parse("tests/results.rs", &source, Language::Rust)).is_empty());
}

#[test]
fn flags_four_rust_mock_constructors() {
    let body = concat!(
        "    MockOne::new();\n",
        "    MockTwo::new();\n",
        "    MockThree::default();\n",
        "    MockFour::default();\n",
    );
    let source = rust_source("#[test]\nfn constructors()", body);
    assert_eq!(
        lines(&run(&parse("tests/constructors.rs", &source, Language::Rust))),
        [(3, "warning")]
    );
}

#[test]
fn flags_inline_rust_internal_mocks_and_scripted_call_counts() {
    let findings = run(&parse("src/service.rs", RUST_INLINE, Language::Rust));
    assert_eq!(lines(&findings), [(4, "warning"), (6, "warning"), (9, "warning")]);
    assert!(findings[0].message.contains("#[automock]"));
    assert!(findings[1].message.contains("mockall::mock!"));
    assert!(findings[2].message.contains(".times(...)"));
    let attached = "#[cfg(test)]\n#[automock]\ntrait InternalService {}\nuse mockall::automock;\n";
    let attached_findings = run(&parse("src/a.rs", attached, Language::Rust));
    assert_eq!(lines(&attached_findings), [(2, "warning")]);
}
