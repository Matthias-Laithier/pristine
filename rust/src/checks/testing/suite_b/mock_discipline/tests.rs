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

#[test]
fn flags_unspecced_python_mocks_and_patches() {
    let parsed = parse("tests/test_mocks.py", PYTHON_UNSPECCED, Language::Python);
    assert_eq!(
        lines(&run(&parsed)),
        [
            (5, "warning"),
            (7, "warning"),
            (8, "warning"),
            (9, "warning"),
            (10, "warning"),
            (11, "warning"),
            (12, "warning")
        ]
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
