mod python;
mod python_scope;
mod rust;
mod rust_fmt;
mod rust_handlers;
mod rust_results;
mod scripts;
mod verdicts;

#[cfg(test)]
mod rust_tests;
#[cfg(test)]
mod tests;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::boundaries::execution_a::rust_paths;
use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};
use verdicts::returned_values;

const CHECK_ID: &str = "SAFE-4";
const PROPAGATE_HINT: &str = "handle a specific recoverable case, translate it while keeping the cause, or let it propagate — do NOT silence it by logging before returning a fallback or listing broad exception tuples";
const NARROW_HINT: &str = "narrow the catch to the expected error, or let the failure propagate — do NOT silence it by logging and returning a fallback";
const RETURN_KEYWORD: &str = "return ";
const PYTHON_KINDS: &[&str] = &["except_clause"];
const SCRIPT_KINDS: &[&str] = &["catch_clause"];
const RUST_KINDS: &[&str] = &[
    "expression_statement",
    "match_arm",
    "if_expression",
    "let_declaration",
    "call_expression",
];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Swallowed Failures",
        summary: concat!(
            "Handlers that hide a failure: silent Python excepts, empty or empty-returning JS/TS/JSX/TSX catches, ",
            "and Rust empty Err(_) arms/if-let consequences, bare .ok() result drops, or let _ = / drop(...) discards ",
            "of known fallible std/tokio/reqwest Results (narrow remove_file/remove_dir cleanup in Drop impls, cleanup ",
            "functions, and error rollback paths, inspect_err handlers, infallible fmt::Write macros, and test/support ",
            "paths are exempt)."
        ),
        languages: CheckLanguages::All,
        run: check_swallowed_failures,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/errors.rs",
    include_str!("tests/fixtures/rust_empty_error_handlers_and_bare_ok_are_reported_source.txt"),
));

pub struct HandlerScope {
    pub logging_callees: FxHashSet<String>,
    pub default_constants: FxHashSet<String>,
}

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Python => PYTHON_KINDS,
        language if language.is_script() => SCRIPT_KINDS,
        Language::Rust => RUST_KINDS,
        _ => &[],
    }
}

struct ClauseSwallowVisitor {
    is_python: bool,
    defaults: FxHashSet<&'static str>,
    returned: FxHashSet<String>,
    scope: Option<HandlerScope>,
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for ClauseSwallowVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let hit = if self.is_python {
            python::clause_finding(parsed, node, &self.defaults, &self.returned, &mut self.scope)
        } else {
            scripts::clause_finding(parsed, node, &mut self.scope, &self.defaults, &self.returned)
        };
        if let Some(finding) = hit {
            self.findings.push(finding);
        }
    }

    fn finish(self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.findings);
    }
}

fn start_clause_visitor<'a>(is_python: bool, defaults: FxHashSet<&'static str>) -> Box<dyn FileVisitor<'a> + 'a> {
    let returned = returned_values(&defaults);
    Box::new(ClauseSwallowVisitor {
        is_python,
        defaults,
        returned,
        scope: None,
        findings: Vec::new(),
    })
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    match parsed.language {
        Language::Python => parsed
            .text
            .contains("except")
            .then(|| start_clause_visitor(true, python::python_logged_defaults())),
        language if language.is_script() => parsed
            .text
            .contains("catch")
            .then(|| start_clause_visitor(false, scripts::script_logged_defaults())),
        Language::Rust => {
            if rust_paths::is_cargo_support(parsed) || rust_paths::is_build_script(parsed) {
                return None;
            }
            rust::start_rust_visitor(parsed)
        }
        _ => None,
    }
}

pub fn check_swallowed_failures(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
