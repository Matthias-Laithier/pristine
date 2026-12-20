use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

mod common;
mod python;
mod python_evidence;
mod python_scope;
mod rust;
mod rust_assertions;
mod rust_evidence;
mod rust_graph;
mod rust_setup;
#[cfg(test)]
mod rust_setup_tests;
#[cfg(test)]
mod rust_tests;
mod script;
mod script_evidence;
#[cfg(test)]
mod tests;

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: "TEST-7",
        anchor: FindingScope::Function,
        title: "Assertion-Free and Weak Tests",
        summary: "Python test_* functions and JS/TS/JSX/TSX test/it callbacks with no assertions (error), or whose only \
                  assertions check bare existence or truthiness ('assert x is not None', 'toBeDefined()'), only verify mock \
                  calls ('assert_called*', 'toHaveBeenCalled*'), or are all nested inside conditionals or loops (warning). \
                  Rust #[test]/#[tokio::test]/#[async_std::test]/#[rstest] functions without #[should_panic] or Result return \
                  are flagged when they have no assertions (error) or only use debug_assert* assertions (warning); Rust test \
                  scopes also warn on discarded known fallible fs/File setup calls ('let _ = ...' or '.ok();').",
        languages: CheckLanguages::All,
        run,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::test_file(
    "tests/orders_test.rs",
    "#[test]\nfn no_assertion() {\n    let _ = compute(1);\n}\n",
));

struct NonRustWeakVisitor;

impl<'a> FileVisitor<'a> for NonRustWeakVisitor {
    fn visit(&mut self, _parsed: &'a ParsedFile, _node: Node<'a>) {}

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        match parsed.language {
            Language::Python => out.extend(python::weak_tests(parsed)),
            language if language.is_script() => out.extend(script::weak_tests(parsed)),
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
    parsed
        .is_test
        .then(|| Box::new(NonRustWeakVisitor) as Box<dyn FileVisitor<'a> + 'a>)
}

fn run(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
