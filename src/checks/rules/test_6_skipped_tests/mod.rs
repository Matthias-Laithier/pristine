use std::num::NonZeroU16;
use std::sync::{LazyLock, OnceLock};

use aho_corasick::AhoCorasick;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::checks::testing::suite_b::rust_attributes::{attribute_name, attributes, is_test_function};
use crate::checks::testing::suite_b::script_scopes::{self, ScriptResolution};
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

mod marks;
mod python;
mod script;
#[cfg(test)]
mod tests;

const RUST_KINDS: &[&str] = &["function_item"];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: "TEST-6",
        anchor: FindingScope::Line,
        title: "Skipped and Focused Tests",
        summary: "Unconditionally skipped tests (Python @pytest.mark.skip, @pytest.mark.skipif(True/1==1, ...), \
                  @unittest.skipUnless(False, ...), non-strict @pytest.mark.xfail, pytestmark skip/xfail, @unittest.skip, \
                  pytest.skip/self.skipTest including inside 'if True:'; JS/TS *.skip, *.skip.each, *.skipIf(true/1===1), \
                  *.runIf(false), *.todo, xit, xtest, xdescribe; Rust #[ignore] on #[test]/#[tokio::test]/#[async_std::test]/#[rstest] \
                  functions) and focused JS/TS tests (*.only, fit, fdescribe).",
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
    "#[test]\n#[ignore]\nfn skipped() {\n    assert_eq!(compute(), 1);\n}\n",
));

const SCRIPT_TOKENS: &[&str] = &[
    "skip",
    "runIf",
    "todo",
    "xit",
    "xtest",
    "xdescribe",
    "only",
    "fit",
    "fdescribe",
];

static SCRIPT_TOKENS_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(SCRIPT_TOKENS).ok());

pub(super) fn property_field_id(language: Language) -> Option<NonZeroU16> {
    static IDS: OnceLock<[Option<NonZeroU16>; 5]> = OnceLock::new();
    let table = IDS.get_or_init(|| {
        [
            Language::Python.ts_language().field_id_for_name("property"),
            Language::TypeScript.ts_language().field_id_for_name("property"),
            Language::Tsx.ts_language().field_id_for_name("property"),
            Language::JavaScript.ts_language().field_id_for_name("property"),
            Language::Rust.ts_language().field_id_for_name("property"),
        ]
    });
    table[language as usize]
}

pub(super) fn is_test_file(parsed: &ParsedFile) -> bool {
    parsed
        .pure_path()
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(script_scopes::is_test_suffix)
}

pub(super) fn resolved_name(resolution: &mut ScriptResolution, parsed: &ParsedFile, call: Node<'_>) -> String {
    let qualified = resolution.qualified(parsed, call);
    let framework = qualified.starts_with("vitest.") || qualified.starts_with("@jest/globals.");
    match framework.then(|| qualified.split_once('.')) {
        Some(Some((_, name))) => name.to_string(),
        _ => qualified,
    }
}

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => RUST_KINDS,
        Language::Python => python::PYTHON_KINDS,
        lang if lang.is_script() => script::SCRIPT_KINDS,
        _ => &[],
    }
}

fn mentions_skip(parsed: &ParsedFile) -> bool {
    match parsed.language {
        Language::Python => parsed.text.contains("skip") || parsed.text.contains("xfail"),
        language if language.is_script() => SCRIPT_TOKENS_AC.as_ref().is_some_and(|ac| ac.is_match(parsed.bytes())),
        _ => false,
    }
}

fn start_rust<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let has_test = parsed.is_test || parsed.text.contains("test") || parsed.text.contains("quickcheck");
    if !has_test || !parsed.text.contains("ignore") || !parsed.text.contains('#') {
        return None;
    }
    Some(Box::new(RustSkippedVisitor::default()))
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if parsed.language == Language::Rust {
        return start_rust(parsed);
    }
    if !parsed.is_test || !mentions_skip(parsed) {
        return None;
    }
    match parsed.language {
        Language::Python => python::start_python(parsed),
        language if language.is_script() => script::start_script(parsed),
        _ => None,
    }
}

#[derive(Default)]
struct RustSkippedVisitor {
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for RustSkippedVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if !is_test_function(parsed, node) {
            return;
        }
        let ignored = attributes(node)
            .into_iter()
            .find(|attribute| attribute_name(parsed, *attribute) == "ignore");
        if let Some(attribute) = ignored {
            let message = format!("skipped test '{}'; {}", parsed.node_text(attribute), marks::SKIP_FIX);
            self.findings.push(marks::error(parsed, attribute, message));
        }
    }

    fn finish(self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.findings);
    }
}

fn run(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
