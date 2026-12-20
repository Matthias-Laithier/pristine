mod scopes;
#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Limit};
use crate::syntax::{
    ANONYMOUS_FUNCTION_KINDS, ELSE_CONTAINERS, IF_KINDS, LEVEL_KINDS, Language, NAME_BINDING_KINDS,
    NAMED_FUNCTION_KINDS, ParsedFile,
};

use scopes::NestingVisitor;

pub const CHECK_ID: &str = "STR-3";
pub const NESTING_LIMIT: Limit = Limit::new(2, 3);
pub(super) const RUST_SCOPE_KINDS: &[&str] = &["impl_item", "mod_item"];

static NESTING_KINDS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let mut kinds = LEVEL_KINDS.to_vec();
    kinds.extend_from_slice(NAMED_FUNCTION_KINDS);
    kinds.extend_from_slice(RUST_SCOPE_KINDS);
    kinds
});

static TEST_FRAMEWORK_CALL: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?s)^(describe|context|suite|it|test|bench|beforeEach|afterEach|beforeAll|afterAll)(\.\w+)*(\(.*\))?$")
        .ok()
});

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::EnclosingFunction,
        title: "Nesting Depth",
        summary: concat!(
            "Control-flow nesting depth per function (target 2, hard limit 3); else-if adds no level, a ",
            "comprehension or lambda adds one."
        ),
        languages: CheckLanguages::All,
        run: check_nesting,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/nesting.rs",
    "fn deeply_nested(a: bool, b: bool, c: bool, d: bool) {\n    if a { if b { if c { if d { run(); } } } }\n}\n",
));

fn is_bound_function(parent: Option<Node<'_>>, parsed: &ParsedFile) -> bool {
    let Some(parent) = parent else {
        return false;
    };
    if NAME_BINDING_KINDS.contains(&parent.kind()) {
        return true;
    }
    parent.kind() == "arguments"
        && parent
            .parent()
            .filter(|call| call.kind() == "call_expression")
            .and_then(|call| call.child_by_field_name("function"))
            .is_some_and(|function| {
                TEST_FRAMEWORK_CALL
                    .as_ref()
                    .is_some_and(|regex| regex.is_match(parsed.node_text(function)))
            })
}

pub(super) fn is_else_if(node: Node<'_>, parent: Option<Node<'_>>) -> bool {
    let Some(parent) = parent else {
        return false;
    };
    ELSE_CONTAINERS.contains(&parent.kind())
        || (IF_KINDS.contains(&parent.kind())
            && parent
                .child_by_field_name("alternative")
                .is_some_and(|alternative| alternative.id() == node.id()))
}

pub(super) fn starts_scope(node: Node<'_>, parsed: &ParsedFile, is_rust: bool) -> bool {
    NAMED_FUNCTION_KINDS.contains(&node.kind())
        || (is_rust && RUST_SCOPE_KINDS.contains(&node.kind()))
        || (!is_rust && ANONYMOUS_FUNCTION_KINDS.contains(&node.kind()) && is_bound_function(node.parent(), parsed))
}

fn visitor_kinds(_language: Language) -> &'static [&'static str] {
    NESTING_KINDS.as_slice()
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    Some(Box::new(NestingVisitor::new(parsed)))
}

fn check_nesting(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
