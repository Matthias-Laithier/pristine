mod forwarding;
#[cfg(test)]
mod tests;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::core::rust_quality::{is_exempt_rust_file, is_in_test, sort_and_dedup};
use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of, named_children};
use forwarding::{args_match_params, extract_simple_params, matching_callee, single_body_call};

const CHECK_ID: &str = "STR-35";
const ATTRIBUTE_KINDS: &[&str] = &["attributes", "attribute_item", "inner_attribute_item"];
pub(super) const COMMENT_KINDS: &[&str] = &["line_comment", "block_comment"];

const WRAPPER_KINDS: &[&str] = &["function_item", "function_signature_item"];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Trivial Wrapper Indirection",
        summary: concat!(
            "Private Rust functions and inherent methods whose entire body only forwards every parameter unchanged and ",
            "in order to another non-generic function or method on `self` without discarding its return value (warning). ",
            "Public APIs, trait impls, generic/attributed/unsafe/async shims, same-file generic monomorphization wrappers, ",
            "semicolon return-value drops, field delegation (`self.inner.*`), constructors, and test scopes are exempt."
        ),
        languages: CheckLanguages::RustOnly,
        run: check_trivial_wrappers,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/wrapper.rs",
    "fn wrap_check(id: u64) -> bool {\n    real_check(id)\n}\n",
));

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    if language.is_rust() { WRAPPER_KINDS } else { &[] }
}

struct TrivialWrappersVisitor<'a> {
    generic_targets: FxHashSet<&'a str>,
    candidates: Vec<Node<'a>>,
}

impl<'a> FileVisitor<'a> for TrivialWrappersVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if named_children(node).iter().any(|c| c.kind() == "type_parameters")
            && let Some(name) = node.child_by_field_name("name")
        {
            self.generic_targets.insert(parsed.node_text(name));
        }
        if node.kind() == "function_item" && !is_in_test(parsed, node) {
            self.candidates.push(node);
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        let mut findings: Vec<Finding> = self
            .candidates
            .into_iter()
            .filter_map(|node| wrapper_finding(parsed, node, &self.generic_targets))
            .collect();
        sort_and_dedup(&mut findings);
        out.extend(findings);
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    (!is_exempt_rust_file(parsed)).then(|| {
        Box::new(TrivialWrappersVisitor {
            generic_targets: FxHashSet::default(),
            candidates: Vec::new(),
        }) as _
    })
}

fn check_trivial_wrappers(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}

fn wrapper_finding(parsed: &ParsedFile, func: Node<'_>, generic_targets: &FxHashSet<&str>) -> Option<Finding> {
    if !is_plain_private_function(func) || in_trait_or_trait_impl(func) {
        return None;
    }
    let name = parsed.node_text(func.child_by_field_name("name")?);
    let (has_self, param_names) = extract_simple_params(parsed, func.child_by_field_name("parameters")?)?;
    if param_names.is_empty() {
        return None;
    }
    let call = single_body_call(func.child_by_field_name("body")?)?;
    let (callee, terminal) = matching_callee(parsed, call, has_self, name)?;
    if generic_targets.contains(terminal) || !args_match_params(parsed, call, &param_names) {
        return None;
    }
    let message = format!(
        "private function '{name}' is a trivial pass-through wrapper around '{callee}'; call '{callee}' directly"
    );
    Some(Finding::code(
        parsed.path.clone(),
        line_of(func),
        CHECK_ID,
        Severity::Warning,
        message,
    ))
}

fn is_plain_private_function(func: Node<'_>) -> bool {
    let has_disqualifier = named_children(func).into_iter().any(|child| {
        matches!(
            child.kind(),
            "visibility_modifier" | "function_modifiers" | "type_parameters" | "where_clause"
        ) || ATTRIBUTE_KINDS.contains(&child.kind())
    });
    !has_disqualifier && !has_leading_attribute(func)
}

fn has_leading_attribute(func: Node<'_>) -> bool {
    let mut sibling = func.prev_sibling();
    while let Some(node) = sibling {
        if ATTRIBUTE_KINDS.contains(&node.kind()) {
            return true;
        }
        if !COMMENT_KINDS.contains(&node.kind()) {
            return false;
        }
        sibling = node.prev_sibling();
    }
    false
}

fn in_trait_or_trait_impl(func: Node<'_>) -> bool {
    let mut current = func.parent();
    while let Some(parent) = current {
        match parent.kind() {
            "trait_item" => return true,
            "impl_item" => return parent.child_by_field_name("trait").is_some(),
            _ => current = parent.parent(),
        }
    }
    false
}
