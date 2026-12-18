use tree_sitter::Node;

use crate::checks::testing::suite_b::script_scopes::ScriptResolution;
use crate::clients::literals::string_content;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;
use crate::syntax::calls::{calls_of, has_unknown_argument};
use crate::syntax::python_calls::{import_bindings, keyword_values, positional_arguments, qualified_callee};
use crate::syntax::python_tests::is_python_test_module;
use crate::syntax::{Language, line_of};

mod over_mocking;
mod rust;
#[cfg(test)]
mod rust_regression;
#[cfg(test)]
mod tests;

const CHECK_ID: &str = "TEST-10";
const MOCK_FIX: &str = "pass spec=RealClass, spec_set=RealClass, or wraps= (never spec=object/dict) so attribute mismatches fail fast, or use a small fake";
const PATCH_FIX: &str = "pass autospec=True, spec=RealClass, wraps=, or a concrete replacement";
const MODULE_MOCK_FIX: &str = "exercise real internal modules and restrict module mocking to external boundaries";
const MENTIONED_TOKENS: &[&str] = &["mock", "doMock", "unstable_mockModule"];
const MODULE_MOCK_METHODS: &[&str] = &["mock", "doMock", "unstable_mockModule"];
const MODULE_MOCK_CALLS: &[&str] = &[
    "vi.mock",
    "vi.doMock",
    "vitest.vi.mock",
    "vitest.vi.doMock",
    "jest.mock",
    "jest.unstable_mockModule",
    "@jest/globals.jest.mock",
    "@jest/globals.jest.unstable_mockModule",
];
const INTERNAL_PREFIXES: &[&str] = &["./", "../", "@/", "~/", "src/"];
const STATIC_ASSET_SUFFIXES: &[&str] = &[
    ".css", ".scss", ".sass", ".less", ".svg", ".png", ".jpg", ".jpeg", ".webp", ".gif", ".ico", ".woff", ".woff2",
    ".json",
];
const MOCK_CONSTRUCTORS: &[&str] = &[
    "unittest.mock.Mock",
    "unittest.mock.MagicMock",
    "unittest.mock.AsyncMock",
    "mock.Mock",
    "mock.MagicMock",
    "mock.AsyncMock",
];
const INVALID_SPEC_NAMES: &[&str] = &["object", "dict", "Any", "type", "list", "set", "tuple"];
const PATCH_POSITIONS: &[(&str, usize)] = &[
    ("unittest.mock.patch", 2),
    ("mock.patch", 2),
    ("mocker.patch", 2),
    ("unittest.mock.patch.object", 3),
    ("mock.patch.object", 3),
    ("mocker.patch.object", 3),
];
const FALLBACK_PATCH_POSITIONS: &[(&str, usize)] = &[("mocker.patch", 2), ("mocker.patch.object", 3)];
const SPEC_NAMES: &[&str] = &["spec", "spec_set"];

pub(super) fn warning(parsed: &ParsedFile, node: Node<'_>, message: impl Into<String>) -> Finding {
    Finding::code(parsed.path.clone(), line_of(node), CHECK_ID, Severity::Warning, message)
}

fn is_valid_spec(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if matches!(node.kind(), "none" | "false" | "dictionary" | "list") {
        return false;
    }
    let last = parsed.node_text(node).rsplit('.').next().unwrap_or("");
    !INVALID_SPEC_NAMES.contains(&last)
}

fn spec_or_wraps(parsed: &ParsedFile, name: &str, value: Node<'_>) -> bool {
    match SPEC_NAMES.contains(&name) {
        true => is_valid_spec(parsed, value),
        false => name == "wraps" && value.kind() != "none",
    }
}

fn patch_spec(parsed: &ParsedFile, name: &str, value: Node<'_>) -> bool {
    if SPEC_NAMES.contains(&name) || name == "autospec" {
        return is_valid_spec(parsed, value);
    }
    matches!(name, "wraps" | "new" | "new_callable") && value.kind() != "none"
}

fn has_mock_spec(parsed: &ParsedFile, arguments: &[Node<'_>]) -> bool {
    has_unknown_argument(arguments)
        || keyword_values(&parsed.text, arguments)
            .iter()
            .any(|(name, value)| spec_or_wraps(parsed, name, *value))
}

fn has_patch_spec(parsed: &ParsedFile, arguments: &[Node<'_>], replacement_position: usize) -> bool {
    let replaced = positional_arguments(arguments).len() >= replacement_position;
    has_unknown_argument(arguments)
        || replaced
        || keyword_values(&parsed.text, arguments)
            .iter()
            .any(|(name, value)| patch_spec(parsed, name, *value))
}

fn lookup_position(name: &str, table: &[(&str, usize)]) -> Option<usize> {
    table
        .iter()
        .find(|(call, _)| *call == name)
        .map(|(_, position)| *position)
}

fn patch_position(qualified: Option<&str>, callee: &str) -> Option<usize> {
    qualified
        .and_then(|name| lookup_position(name, PATCH_POSITIONS))
        .or_else(|| lookup_position(callee, FALLBACK_PATCH_POSITIONS))
}

fn python_discipline(parsed: &ParsedFile) -> Vec<Finding> {
    if !is_python_test_module(parsed) {
        return Vec::new();
    }
    let bindings = import_bindings(parsed);
    let mut findings = Vec::new();
    for (call, callee, arguments) in calls_of(parsed, "call") {
        let qualified = qualified_callee(&callee, &bindings);
        let constructor = qualified
            .as_deref()
            .is_some_and(|name| MOCK_CONSTRUCTORS.contains(&name));
        if constructor && !has_mock_spec(parsed, &arguments) {
            findings.push(warning(parsed, call, format!("unspecced '{callee}()'; {MOCK_FIX}")));
            continue;
        }
        let Some(position) = patch_position(qualified.as_deref(), &callee) else {
            continue;
        };
        if !has_patch_spec(parsed, &arguments, position) {
            findings.push(warning(parsed, call, format!("unspecced '{callee}()'; {PATCH_FIX}")));
        }
    }
    findings
}

fn has_static_asset_suffix(path: &str) -> bool {
    let path = path.as_bytes();
    STATIC_ASSET_SUFFIXES.iter().any(|suffix| {
        path.len() >= suffix.len() && path[path.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
    })
}

fn is_internal_code_specifier(specifier: &str) -> bool {
    INTERNAL_PREFIXES.iter().any(|prefix| specifier.starts_with(prefix))
        && !has_static_asset_suffix(specifier.split('?').next().unwrap_or(""))
}

fn internal_specifier(parsed: &ParsedFile, call: Node<'_>) -> Option<String> {
    let arguments = call.child_by_field_name("arguments")?;
    let first = arguments.named_child(0).filter(|_| arguments.named_child_count() > 0)?;
    string_content(parsed, Some(first)).filter(|specifier| is_internal_code_specifier(specifier))
}

fn is_module_mock_candidate(callee: &str) -> bool {
    callee
        .rsplit_once('.')
        .is_none_or(|(_, tail)| MODULE_MOCK_METHODS.contains(&tail))
}

fn script_module_mocks(parsed: &ParsedFile) -> Vec<Finding> {
    let mut resolution = ScriptResolution::default();
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter_map(|call| {
            let callee = parsed.callee_of(call);
            let mocked = is_module_mock_candidate(&callee)
                && MODULE_MOCK_CALLS.contains(&resolution.qualified(parsed, call).as_str());
            let specifier = mocked.then(|| internal_specifier(parsed, call)).flatten()?;
            let message = format!("internal module mock '{callee}(\"{specifier}\")'; {MODULE_MOCK_FIX}");
            Some(warning(parsed, call, message))
        })
        .collect()
}

fn mentions_mock(parsed: &ParsedFile) -> bool {
    match parsed.language {
        Language::Python => parsed.text.contains("Mock") || parsed.text.contains("patch"),
        language if language.is_script() => MENTIONED_TOKENS.iter().any(|token| parsed.text.contains(token)),
        _ => false,
    }
}

pub(super) fn run(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language == Language::Rust {
        return rust::run(parsed);
    }
    if !parsed.is_test || !mentions_mock(parsed) {
        return Vec::new();
    }
    match parsed.language {
        Language::Python => python_discipline(parsed),
        language if language.is_script() => script_module_mocks(parsed),
        _ => Vec::new(),
    }
}
