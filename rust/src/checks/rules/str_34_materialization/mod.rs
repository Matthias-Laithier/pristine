mod methods;
#[cfg(test)]
mod tests;

use tree_sitter::Node;

use crate::checks::core::rust_quality::{is_exempt_rust_file, is_in_test, method_call_parts, sort_and_dedup};
use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of};
use methods::{
    LAZY_SINGLE_PASS_ADAPTERS, TERMINAL_SINGLE_PASS_CONSUMERS, TO_VEC_READ_ZERO_ARG, is_borrow_read_method,
    is_vec_turbofish,
};

const CHECK_ID: &str = "STR-34";
const CALL_KINDS: &[&str] = &["call_expression"];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Unnecessary Materialization and Redundant Allocations",
        summary: concat!(
            "Provably redundant Rust materializations and clones discarded immediately (warning): ",
            "`.collect::<Vec<_>>().len()/is_empty()`, `.collect::<Vec<_>>().into_iter()/iter()` chained through lazy ",
            "adapters into a single-pass terminal `Iterator` consumer, `.to_vec().iter()/len()/is_empty()`, and ",
            "`.clone()`/`.to_owned()` followed immediately by `&self` read-only methods. Ownership-producing ",
            "`.to_vec().into_iter()`, escaping iterators, `DoubleEndedIterator`/`ExactSizeIterator` steps (`.rev()`, ",
            "`.next_back()`, `.len()`), and test scopes are exempt."
        ),
        languages: CheckLanguages::RustOnly,
        run: check_materialization,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/materialize.rs",
    "fn count(items: &[i32]) -> usize {\n    items.iter().collect::<Vec<_>>().len()\n}\n",
));

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    if language.is_rust() { CALL_KINDS } else { &[] }
}

struct MaterializationVisitor(Vec<Finding>);

impl<'a> FileVisitor<'a> for MaterializationVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if !is_in_test(parsed, node)
            && let Some(hit) = call_finding(parsed, node)
        {
            self.0.push(hit);
        }
    }

    fn finish(mut self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        sort_and_dedup(&mut self.0);
        out.extend(self.0);
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    (!is_exempt_rust_file(parsed)).then(|| Box::new(MaterializationVisitor(Vec::new())) as _)
}

fn check_materialization(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}

fn call_finding(parsed: &ParsedFile, outer_call: Node<'_>) -> Option<Finding> {
    let (receiver, outer_method, outer_args, _) = method_call_parts(parsed, outer_call)?;
    let (_, inner_method, inner_args, inner_type_args) = method_call_parts(parsed, receiver)?;
    if inner_args.named_child_count() != 0 {
        return None;
    }
    let outer_arity = outer_args.named_child_count();
    let redundant = match inner_method {
        "collect" => is_vec_collect_waste(parsed, outer_call, outer_method, outer_arity, inner_type_args),
        "to_vec" => outer_arity == 0 && TO_VEC_READ_ZERO_ARG.contains(&outer_method),
        "clone" | "to_owned" => is_borrow_read_method(outer_method, outer_arity),
        _ => false,
    };
    if !redundant {
        return None;
    }
    let message = format!(
        "unnecessary materialization `.{inner_method}().{outer_method}(...)`; operate on the iterator or borrowed value directly without allocating"
    );
    Some(Finding::code(
        parsed.path.clone(),
        line_of(outer_call),
        CHECK_ID,
        Severity::Warning,
        message,
    ))
}

fn is_vec_collect_waste<'a>(
    parsed: &'a ParsedFile,
    outer_call: Node<'a>,
    outer_method: &str,
    outer_arity: usize,
    type_args: Option<Node<'a>>,
) -> bool {
    if outer_arity != 0 {
        return false;
    }
    let Some(args) = type_args else {
        return false;
    };
    if !is_vec_turbofish(parsed.node_text(args)) {
        return false;
    }
    match outer_method {
        "len" | "is_empty" => true,
        "into_iter" | "iter" => reaches_terminal_single_pass_consumer(parsed, outer_call),
        _ => false,
    }
}

fn reaches_terminal_single_pass_consumer<'a>(parsed: &'a ParsedFile, mut current: Node<'a>) -> bool {
    while let Some((parent_call, method)) = parent_method_call(parsed, current) {
        if TERMINAL_SINGLE_PASS_CONSUMERS.contains(&method) {
            return true;
        }
        if !LAZY_SINGLE_PASS_ADAPTERS.contains(&method) {
            return false;
        }
        current = parent_call;
    }
    false
}

fn parent_method_call<'a>(parsed: &'a ParsedFile, call: Node<'a>) -> Option<(Node<'a>, &'a str)> {
    let parent_field = call.parent().filter(|node| node.kind() == "field_expression")?;
    let mut parent = parent_field.parent()?;
    if parent.kind() == "generic_function" {
        parent = parent.parent()?;
    }
    let parent_call = (parent.kind() == "call_expression").then_some(parent)?;
    let (_, method, _, _) = method_call_parts(parsed, parent_call)?;
    Some((parent_call, method))
}
