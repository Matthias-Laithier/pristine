use tree_sitter::Node;

use super::script_scopes::ScriptResolution;
use crate::clients::literals::string_content;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::{callee_of, has_unknown_argument};
use crate::syntax::python_calls::{import_bindings, keyword_values, positional_arguments, qualified_callee};
use crate::syntax::python_tests::is_python_test_module;
use crate::syntax::{Language, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "TEST-10";
const MOCK_FIX: &str = "pass spec=RealClass, spec_set=RealClass, or wraps= (never spec=object/dict) so attribute mismatches fail fast, or use a small fake";
const PATCH_FIX: &str = "pass autospec=True, spec=RealClass, wraps=, or a concrete replacement";
const MODULE_MOCK_FIX: &str = "exercise real internal modules and restrict module mocking to external boundaries";
const INTERNAL_PREFIXES: &[&str] = &["./", "../", "@/", "~/", "src/"];
const STATIC_ASSET_SUFFIXES: &[&str] = &[
    ".css", ".scss", ".sass", ".less", ".svg", ".png", ".jpg", ".jpeg", ".webp", ".gif", ".ico", ".woff", ".woff2",
    ".json",
];

fn warning(parsed: &ParsedFile, node: Node<'_>, message: impl Into<String>) -> Finding {
    Finding::code(parsed.path.clone(), line_of(node), CHECK_ID, Severity::Warning, message)
}

fn is_valid_spec(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if matches!(node.kind(), "none" | "false" | "dictionary" | "list") {
        return false;
    }
    !matches!(
        parsed.node_text(node).rsplit('.').next().unwrap_or(""),
        "object" | "dict" | "Any" | "type" | "list" | "set" | "tuple"
    )
}

fn has_mock_spec(parsed: &ParsedFile, arguments: &[Node<'_>]) -> bool {
    if has_unknown_argument(arguments) {
        return true;
    }
    let keywords = keyword_values(&parsed.text, arguments);
    if ["spec", "spec_set"]
        .into_iter()
        .any(|name| keywords.get(name).is_some_and(|node| is_valid_spec(parsed, *node)))
    {
        return true;
    }
    keywords.get("wraps").is_some_and(|node| node.kind() != "none")
}

fn has_patch_spec(parsed: &ParsedFile, arguments: &[Node<'_>], replacement_position: usize) -> bool {
    if has_unknown_argument(arguments) || positional_arguments(arguments).len() >= replacement_position {
        return true;
    }
    let keywords = keyword_values(&parsed.text, arguments);
    if ["autospec", "spec", "spec_set"]
        .into_iter()
        .any(|name| keywords.get(name).is_some_and(|node| is_valid_spec(parsed, *node)))
    {
        return true;
    }
    ["wraps", "new", "new_callable"]
        .into_iter()
        .any(|name| keywords.get(name).is_some_and(|node| node.kind() != "none"))
}

fn python_mock_discipline(parsed: &ParsedFile) -> Vec<Finding> {
    if !is_python_test_module(parsed) {
        return Vec::new();
    }
    let bindings = import_bindings(parsed);
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&["call"]) {
        let callee = callee_of(&parsed.text, call);
        let qualified = qualified_callee(&callee, &bindings);
        let arguments = call
            .child_by_field_name("arguments")
            .map(named_children)
            .unwrap_or_default();
        if qualified.as_deref().is_some_and(|name| {
            matches!(
                name,
                "unittest.mock.Mock"
                    | "unittest.mock.MagicMock"
                    | "unittest.mock.AsyncMock"
                    | "mock.Mock"
                    | "mock.MagicMock"
                    | "mock.AsyncMock"
            )
        }) && !has_mock_spec(parsed, &arguments)
        {
            findings.push(warning(parsed, call, format!("unspecced '{callee}()'; {MOCK_FIX}")));
            continue;
        }
        let replacement_position = match qualified.as_deref() {
            Some("unittest.mock.patch" | "mock.patch" | "mocker.patch") => Some(2),
            Some("unittest.mock.patch.object" | "mock.patch.object" | "mocker.patch.object") => Some(3),
            _ => match callee.as_ref() {
                "mocker.patch" => Some(2),
                "mocker.patch.object" => Some(3),
                _ => None,
            },
        };
        if replacement_position.is_some_and(|position| !has_patch_spec(parsed, &arguments, position)) {
            findings.push(warning(parsed, call, format!("unspecced '{callee}()'; {PATCH_FIX}")));
        }
    }
    findings
}

fn is_module_mock_call(name: &str) -> bool {
    matches!(
        name,
        "vi.mock"
            | "vi.doMock"
            | "vitest.vi.mock"
            | "vitest.vi.doMock"
            | "jest.mock"
            | "jest.unstable_mockModule"
            | "@jest/globals.jest.mock"
            | "@jest/globals.jest.unstable_mockModule"
    )
}

fn is_internal_code_specifier(specifier: Option<&str>) -> bool {
    let Some(specifier) = specifier else {
        return false;
    };
    if !INTERNAL_PREFIXES.iter().any(|prefix| specifier.starts_with(prefix)) {
        return false;
    }
    let path = specifier.split('?').next().unwrap_or("").to_lowercase();
    !STATIC_ASSET_SUFFIXES.iter().any(|suffix| path.ends_with(suffix))
}

fn script_mock_discipline(parsed: &ParsedFile) -> Vec<Finding> {
    let mut resolution = ScriptResolution::new();
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        if !is_module_mock_call(&resolution.qualified(parsed, call)) {
            continue;
        }
        let Some(arguments) = call.child_by_field_name("arguments") else {
            continue;
        };
        if arguments.named_child_count() == 0 {
            continue;
        }
        let Some(first) = arguments.named_child(0) else {
            continue;
        };
        let specifier = string_content(parsed, Some(first));
        if is_internal_code_specifier(specifier.as_deref()) {
            let callee = callee_of(&parsed.text, call);
            let specifier = specifier.expect("internal specifier is present");
            findings.push(warning(
                parsed,
                call,
                format!("internal module mock '{callee}(\"{specifier}\")'; {MODULE_MOCK_FIX}"),
            ));
        }
    }
    findings
}

fn mentions_mock(parsed: &ParsedFile) -> bool {
    match parsed.language {
        Language::Python => parsed.text.contains("Mock") || parsed.text.contains("patch"),
        language if language.is_script() => ["mock", "doMock", "unstable_mockModule"]
            .into_iter()
            .any(|token| parsed.text.contains(token)),
        _ => false,
    }
}

pub(super) fn run(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.is_test || !mentions_mock(parsed) {
        return Vec::new();
    }
    match parsed.language {
        Language::Python => python_mock_discipline(parsed),
        language if language.is_script() => script_mock_discipline(parsed),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::testing::suite_b::test_support::{lines, parse};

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
        let parsed = parse("tests/test_good_mocks.py", PYTHON_ALLOWED, Language::Python);
        assert!(run(&parsed).is_empty());
        let production = parse("app/service.py", PYTHON_UNSPECCED, Language::Python);
        assert!(run(&production).is_empty());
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
        let parsed = parse("tests/orders.test.ts", source, Language::TypeScript);
        let findings = run(&parsed);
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
        assert_eq!(
            findings[0].message,
            "internal module mock 'vi.mock(\"./auth\")'; exercise real internal modules and restrict module mocking to external boundaries"
        );
        let production = parse("src/orders.ts", source, Language::TypeScript);
        assert!(run(&production).is_empty());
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
        let parsed = parse("tests/app.test.tsx", assets, Language::Tsx);
        assert!(run(&parsed).is_empty());

        let shadowed = "const vi = { mock: () => {} };\nvi.mock(\"./auth\");\n";
        let parsed = parse("tests/shadow.test.ts", shadowed, Language::TypeScript);
        assert!(run(&parsed).is_empty());
    }
}
