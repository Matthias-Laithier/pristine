use memchr::memmem;
use tree_sitter::Node;

use super::common::{PY_EMPTY_FIX, Weakness, finding};
use super::rust_assertions::LocalMacros;
use super::rust_evidence::find_weak_tests;
use super::rust_setup::{scope_has_setup_mention, setup_finding_in_scope};
use crate::checks::definitions::FileVisitor;
use crate::checks::testing::rust_test_scope_ranges;
use crate::checks::testing::suite_b::rust_attributes::{
    any_attribute, attribute_name, has_attribute, is_test_function,
};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, kind_id_for};

pub(super) const RUST_KINDS: &[&str] = &[
    "function_item",
    "let_declaration",
    "expression_statement",
    "macro_definition",
];

const DEBUG_ONLY_FIX: &str = "only uses debug_assert* assertions, which are compiled out in release builds; use assert!/assert_eq!/assert_ne! instead";

#[derive(Clone, Copy)]
struct WeakKindIds {
    function: u16,
    let_decl: u16,
    expr_stmt: u16,
    macro_def: u16,
}

impl WeakKindIds {
    fn new() -> Self {
        let lang = Language::Rust;
        Self {
            function: kind_id_for(lang, "function_item"),
            let_decl: kind_id_for(lang, "let_declaration"),
            expr_stmt: kind_id_for(lang, "expression_statement"),
            macro_def: kind_id_for(lang, "macro_definition"),
        }
    }
}

fn returns_result(parsed: &ParsedFile, function: Node<'_>) -> bool {
    let Some(ty) = function.child_by_field_name("return_type") else {
        return false;
    };
    if ty.kind() == "generic_type" {
        return parsed
            .text_of(ty.child_by_field_name("type"))
            .is_some_and(|text| text.ends_with("Result"));
    }
    parsed.node_text(ty).rsplit("::").next() == Some("TestCaseResult")
        && any_attribute(function, |attr| {
            attribute_name(parsed, attr).rsplit("::").next() == Some("proptest")
        })
}

fn returns_quickcheck_outcome(parsed: &ParsedFile, function: Node<'_>) -> bool {
    let is_quickcheck = any_attribute(function, |attr| {
        attribute_name(parsed, attr).rsplit("::").next() == Some("quickcheck")
    });
    if !is_quickcheck {
        return false;
    }
    parsed
        .text_of(function.child_by_field_name("return_type"))
        .is_some_and(|ty| {
            let short = ty.rsplit("::").next().unwrap_or(ty).trim();
            matches!(short, "bool" | "TestResult")
        })
}

fn has_expected_case_attribute(parsed: &ParsedFile, function: Node<'_>) -> bool {
    any_attribute(function, |attr| {
        let short = attribute_name(parsed, attr).rsplit("::").next().unwrap_or("");
        matches!(short, "test_case" | "test_matrix") && parsed.node_text(attr).contains("=>")
    })
}

fn is_exempt_test_contract(parsed: &ParsedFile, function: Node<'_>) -> bool {
    has_attribute(parsed, function, &["should_panic"])
        || returns_result(parsed, function)
        || returns_quickcheck_outcome(parsed, function)
        || has_expected_case_attribute(parsed, function)
}

fn test_weakness_finding(parsed: &ParsedFile, function: Node<'_>, debug_only: bool) -> Finding {
    let name = parsed.text_of(function.child_by_field_name("name")).unwrap_or("");
    if debug_only {
        return finding(
            parsed,
            function,
            Severity::Warning,
            format!("test '{name}' {DEBUG_ONLY_FIX}"),
        );
    }
    let weakness = Weakness::Empty;
    finding(
        parsed,
        function,
        weakness.severity(),
        weakness.message(Some(name), PY_EMPTY_FIX),
    )
}

struct RustWeakVisitor<'a> {
    ids: WeakKindIds,
    check_setup: bool,
    check_tests: bool,
    check_macros: bool,
    all_fns: Vec<Node<'a>>,
    tests: Vec<Node<'a>>,
    local_macros: LocalMacros<'a>,
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for RustWeakVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let id = node.kind_id();
        if self.check_tests && id == self.ids.function {
            self.all_fns.push(node);
            if is_test_function(parsed, node) && !is_exempt_test_contract(parsed, node) {
                self.tests.push(node);
            }
        } else if self.check_setup && (id == self.ids.let_decl || id == self.ids.expr_stmt) {
            if let Some(item) = setup_finding_in_scope(parsed, node) {
                self.findings.push(item);
            }
        } else if self.check_macros && id == self.ids.macro_def {
            self.local_macros.record(parsed, node);
        }
    }

    fn finish(mut self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if !self.tests.is_empty() {
            self.findings.extend(
                find_weak_tests(parsed, self.tests, self.local_macros, &self.all_fns)
                    .into_iter()
                    .map(|(function, debug_only)| test_weakness_finding(parsed, function, debug_only)),
            );
            self.findings.sort_by_key(|item| item.line);
        }
        out.extend(self.findings);
    }
}

pub(super) fn start_rust<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let bytes = parsed.bytes();
    let has_test_word = memmem::find(bytes, b"test").is_some() || memmem::find(bytes, b"quickcheck").is_some();
    if !parsed.is_test && !has_test_word {
        return None;
    }
    let scope = rust_test_scope_ranges(parsed, false);
    if scope.is_empty() {
        return None;
    }
    let check_setup = scope_has_setup_mention(bytes, &scope);
    let check_tests = has_test_word && memchr::memchr(b'#', bytes).is_some();
    if !check_setup && !check_tests {
        return None;
    }
    Some(Box::new(RustWeakVisitor {
        ids: WeakKindIds::new(),
        check_setup,
        check_tests,
        check_macros: check_tests
            && memmem::find(bytes, b"macro_rules").is_some()
            && memchr::memchr(b'!', bytes).is_some(),
        all_fns: Vec::new(),
        tests: Vec::new(),
        local_macros: LocalMacros::default(),
        findings: Vec::new(),
    }))
}
