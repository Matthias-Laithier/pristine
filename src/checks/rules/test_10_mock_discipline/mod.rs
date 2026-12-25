use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{Language, ParsedFile, line_of};

mod over_mocking;
mod python;
mod rust;
#[cfg(test)]
mod rust_regression_tests;
mod script;
#[cfg(test)]
mod tests;

const CHECK_ID: &str = "TEST-10";
const MENTIONED_TOKENS: &[&str] = &["mock", "doMock", "unstable_mockModule"];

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

struct NonRustMockVisitor<'a> {
    may_alias: bool,
    calls: Vec<Node<'a>>,
}

impl<'a> FileVisitor<'a> for NonRustMockVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if parsed.language == Language::Python {
            let fn_field = field_ids(Language::Python).function;
            let callee = child_by_field_id(node, fn_field)
                .map(|function| parsed.node_text(function))
                .unwrap_or("");
            if self.may_alias || callee.contains("Mock") || callee.contains("patch") {
                self.calls.push(node);
            }
        } else if script::is_candidate_call(parsed, node) {
            self.calls.push(node);
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if self.calls.is_empty() {
            return;
        }
        match parsed.language {
            Language::Python => out.extend(python::python_discipline(parsed, &self.calls)),
            language if language.is_script() => out.extend(script::script_module_mocks(parsed, &self.calls)),
            _ => {}
        }
    }
}

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => rust::RUST_KINDS,
        Language::Python => &["call"],
        lang if lang.is_script() => &["call_expression"],
        _ => &[],
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if parsed.language == Language::Rust {
        return rust::start_rust(parsed);
    }
    (parsed.is_test && mentions_mock(parsed)).then(|| {
        Box::new(NonRustMockVisitor {
            may_alias: parsed.language == Language::Python && parsed.text.contains(" as "),
            calls: Vec::new(),
        }) as Box<dyn FileVisitor<'a> + 'a>
    })
}

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::test_file(
    "tests/orders_test.rs",
    "use mockall::mock;\n#[cfg(test)]\nmod tests {\n    mockall::mock! { pub InternalService {} }\n}\n",
));

pub(super) fn warning(parsed: &ParsedFile, node: Node<'_>, message: impl Into<String>) -> Finding {
    Finding::code(parsed.path.clone(), line_of(node), CHECK_ID, Severity::Warning, message)
}

fn mentions_mock(parsed: &ParsedFile) -> bool {
    match parsed.language {
        Language::Python => parsed.text.contains("Mock") || parsed.text.contains("patch"),
        language if language.is_script() => {
            MENTIONED_TOKENS.iter().any(|token| parsed.text.contains(token))
                && script::mentions_module_mock(&parsed.text)
        }
        _ => false,
    }
}

fn run(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
