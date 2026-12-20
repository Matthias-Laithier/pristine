use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;
use crate::syntax::calls::{calls_of, has_unknown_argument};
use crate::syntax::python_calls::{import_bindings, keyword_values, positional_arguments, qualified_callee};
use crate::syntax::python_tests::is_python_test_module;
use crate::syntax::{Language, line_of};

mod over_mocking;
mod rust;
#[cfg(test)]
mod rust_regression_tests;
mod script;
#[cfg(test)]
mod tests;

const CHECK_ID: &str = "TEST-10";
const MOCK_FIX: &str = "pass spec=RealClass, spec_set=RealClass, or wraps= (never spec=object/dict) so attribute mismatches fail fast, or use a small fake";
const PATCH_FIX: &str = "pass autospec=True, spec=RealClass, wraps=, or a concrete replacement";
const MENTIONED_TOKENS: &[&str] = &["mock", "doMock", "unstable_mockModule"];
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

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Over-Mocking and Unspecced Mocks",
        summary: "Python test modules that construct Mock/MagicMock/AsyncMock without spec=, spec_set=, or wraps=, or call \
                  patch/patch.object without autospec=True, spec=, spec_set=, wraps=, new=, new_callable=, or a positional \
                  replacement. JS/TS/JSX/TSX test files that mock relative or local internal modules with vi.mock, vi.doMock, \
                  jest.mock, or jest.unstable_mockModule. Rust test scopes flag mockall::mock! and #[automock] on internal \
                  collaborators and heavy mock setup or over-specified .times(...) call counts (4+ setups per test).",
        languages: CheckLanguages::All,
        run,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

struct NonRustMockVisitor;

impl<'a> FileVisitor<'a> for NonRustMockVisitor {
    fn visit(&mut self, _parsed: &'a ParsedFile, _node: Node<'a>) {}

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        match parsed.language {
            Language::Python => out.extend(python_discipline(parsed)),
            language if language.is_script() => out.extend(script::script_module_mocks(parsed)),
            _ => {}
        }
    }
}

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => rust::RUST_KINDS,
        Language::Python => &["module"],
        lang if lang.is_script() => &["program"],
        _ => &[],
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if parsed.language == Language::Rust {
        return rust::start_rust(parsed);
    }
    (parsed.is_test && mentions_mock(parsed)).then(|| Box::new(NonRustMockVisitor) as Box<dyn FileVisitor<'a> + 'a>)
}

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::test_file(
    "tests/orders_test.rs",
    "use mockall::mock;\n#[cfg(test)]\nmod tests {\n    mockall::mock! { pub InternalService {} }\n}\n",
));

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

fn mentions_mock(parsed: &ParsedFile) -> bool {
    match parsed.language {
        Language::Python => parsed.text.contains("Mock") || parsed.text.contains("patch"),
        language if language.is_script() => MENTIONED_TOKENS.iter().any(|token| parsed.text.contains(token)),
        _ => false,
    }
}

fn run(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
