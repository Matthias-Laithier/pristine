mod contract;
mod script;
mod suppressions;
#[cfg(test)]
mod tests;

use std::num::NonZeroU16;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::Finding;
use crate::syntax::fields::field_ids;
use crate::syntax::{Language, ParsedFile, kind_id_for};
use contract::{
    ANY_NAMES, CAST_NAMES, CHECK_ID, DECLARATION_SUFFIXES, SUMMARY, bound_targets, cast_finding,
    push_annotation_findings,
};
use script::{SCRIPT_VISITOR_KINDS, start_script_visitor};
use suppressions::suppression_findings;

const PYTHON_VISITOR_KINDS: &[&str] = &["type", "call"];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Type Checker Escapes",
        summary: SUMMARY,
        languages: CheckLanguages::PythonAndTypeScript,
        run,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

struct PythonVisitor {
    type_id: u16,
    call_id: u16,
    func_field: Option<NonZeroU16>,
    any_targets: FxHashSet<String>,
    cast_targets: FxHashSet<String>,
    check_suppressions: bool,
    seen: FxHashSet<usize>,
    any_findings: Vec<Finding>,
    cast_findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for PythonVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let id = node.kind_id();
        if id == self.type_id && !self.any_targets.is_empty() {
            push_annotation_findings(parsed, node, &self.any_targets, &mut self.seen, &mut self.any_findings);
        } else if id == self.call_id && !self.cast_targets.is_empty() {
            self.cast_findings
                .extend(cast_finding(parsed, node, &self.cast_targets, self.func_field));
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.any_findings);
        out.extend(self.cast_findings);
        if self.check_suppressions {
            out.extend(suppression_findings(parsed));
        }
    }
}

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::TypeScript | Language::Tsx => SCRIPT_VISITOR_KINDS,
        Language::Python => PYTHON_VISITOR_KINDS,
        _ => &[],
    }
}

fn start_python_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let text = parsed.text.as_str();
    let check_suppressions = text.contains("ignore") && (text.contains("type:") || text.contains("pyright:"));
    let check_escapes =
        !parsed.is_ascii() || (text.contains("typing") && (text.contains("Any") || text.contains("cast")));
    let (any_targets, cast_targets) = if check_escapes {
        let bindings = parsed.import_bindings();
        (
            bound_targets(&bindings, ANY_NAMES, "Any"),
            bound_targets(&bindings, CAST_NAMES, "cast"),
        )
    } else {
        (FxHashSet::default(), FxHashSet::default())
    };
    if any_targets.is_empty() && cast_targets.is_empty() && !check_suppressions {
        return None;
    }
    Some(Box::new(PythonVisitor {
        type_id: kind_id_for(Language::Python, "type"),
        call_id: kind_id_for(Language::Python, "call"),
        func_field: field_ids(Language::Python).function,
        any_targets,
        cast_targets,
        check_suppressions,
        seen: FxHashSet::default(),
        any_findings: Vec::new(),
        cast_findings: Vec::new(),
    }))
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if DECLARATION_SUFFIXES.iter().any(|suffix| parsed.path.ends_with(suffix)) {
        return None;
    }
    match parsed.language {
        Language::TypeScript | Language::Tsx => start_script_visitor(parsed, true),
        Language::Python => start_python_visitor(parsed),
        _ => None,
    }
}

pub fn run(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
