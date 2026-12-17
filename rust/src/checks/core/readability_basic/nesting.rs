use std::cmp::Ordering;
use std::cmp::Reverse;
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Limit};
use crate::syntax::{
    ANONYMOUS_FUNCTION_KINDS, ELSE_CONTAINERS, IF_KINDS, LEVEL_KINDS, NAME_BINDING_KINDS, NAMED_FUNCTION_KINDS,
    ParsedFile, line_of,
};

pub const CHECK_ID: &str = "STR-3";
pub const NESTING_LIMIT: Limit = Limit::new(2, 3);

static TEST_FRAMEWORK_PREFIXES: &[&str] = &[
    "describe",
    "context",
    "suite",
    "it",
    "test",
    "bench",
    "beforeEach",
    "afterEach",
    "beforeAll",
    "afterAll",
];

static TEST_FRAMEWORK_CALL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)^(describe|context|suite|it|test|bench|beforeEach|afterEach|beforeAll|afterAll)(\.\w+)*(\(.*\))?$")
        .expect("valid test framework call regex")
});

static NESTING_KINDS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let mut kinds = LEVEL_KINDS.to_vec();
    kinds.extend_from_slice(NAMED_FUNCTION_KINDS);
    kinds
});

static LEVEL_ORDER: LazyLock<FxHashMap<&'static str, usize>> = LazyLock::new(|| {
    LEVEL_KINDS
        .iter()
        .enumerate()
        .map(|(index, &kind)| (kind, index))
        .collect()
});

fn is_test_call(parent: Node<'_>, parsed: &ParsedFile) -> bool {
    let Some(call) = parent.parent() else {
        return false;
    };
    if call.kind() != "call_expression" {
        return false;
    }
    let function = call.child_by_field_name("function");
    let text = function.map(|node| parsed.node_text(node)).unwrap_or("");
    TEST_FRAMEWORK_PREFIXES.iter().any(|prefix| text.starts_with(prefix)) && TEST_FRAMEWORK_CALL.is_match(text)
}

fn is_bound_function(parent: Option<Node<'_>>, parsed: &ParsedFile) -> bool {
    let Some(parent) = parent else {
        return false;
    };
    NAME_BINDING_KINDS.contains(&parent.kind()) || (parent.kind() == "arguments" && is_test_call(parent, parsed))
}

fn is_else_if(node: Node<'_>, parent: Option<Node<'_>>) -> bool {
    let Some(parent) = parent else {
        return false;
    };
    ELSE_CONTAINERS.contains(&parent.kind())
        || (IF_KINDS.contains(&parent.kind())
            && parent
                .child_by_field_name("alternative")
                .is_some_and(|alternative| alternative.id() == node.id()))
}

#[derive(Clone)]
struct ScopeDepth<'a> {
    scope: Node<'a>,
    depth: usize,
    deepest: Option<Node<'a>>,
    first_report: Option<(usize, Reverse<usize>)>,
}

struct MergedScope<'a> {
    scope: Node<'a>,
    depth: usize,
    node: Node<'a>,
    first_report: (usize, Reverse<usize>),
}

fn scan_depths(parsed: &ParsedFile) -> Vec<ScopeDepth<'_>> {
    let mut scopes = vec![ScopeDepth {
        scope: parsed.root(),
        depth: 0,
        deepest: None,
        first_report: None,
    }];
    let mut order: Vec<usize> = Vec::new();
    let mut stack: Vec<(usize, usize, usize)> = vec![(parsed.root().end_byte(), 0, 0)];
    for node in parsed.nodes_of(&NESTING_KINDS) {
        let start = node.start_byte();
        while let Some(&(end, _, _)) = stack.last() {
            if start < end {
                break;
            }
            stack.pop();
        }
        let Some(&(_, scope_index, depth)) = stack.last() else {
            break;
        };
        let kind = node.kind();
        if NAMED_FUNCTION_KINDS.contains(&kind)
            || (ANONYMOUS_FUNCTION_KINDS.contains(&kind) && is_bound_function(node.parent(), parsed))
        {
            let index = scopes.len();
            scopes.push(ScopeDepth {
                scope: node,
                depth: 0,
                deepest: None,
                first_report: None,
            });
            stack.push((node.end_byte(), index, 0));
            continue;
        }
        if IF_KINDS.contains(&kind) && is_else_if(node, node.parent()) {
            continue;
        }
        let next_depth = depth + 1;
        stack.push((node.end_byte(), scope_index, next_depth));
        let scope = &mut scopes[scope_index];
        if scope.deepest.is_none() {
            order.push(scope_index);
        }
        if next_depth > scope.depth {
            scope.depth = next_depth;
            scope.deepest = Some(node);
        }
        if next_depth > NESTING_LIMIT.target {
            let level = LEVEL_ORDER.get(kind).copied().unwrap_or(usize::MAX);
            let report = (level, Reverse(start));
            scope.first_report = Some(scope.first_report.map_or(report, |current| current.min(report)));
        }
    }
    order.into_iter().map(|index| scopes[index].clone()).collect()
}

fn better_candidate(depth: usize, node: Node<'_>, previous_depth: usize, previous: Node<'_>) -> bool {
    depth
        .cmp(&previous_depth)
        .then_with(|| previous.start_byte().cmp(&node.start_byte()))
        .then_with(|| node.end_byte().cmp(&previous.end_byte()))
        == Ordering::Greater
}

fn merge_scopes(scopes: Vec<ScopeDepth<'_>>) -> Vec<MergedScope<'_>> {
    let mut merged: Vec<MergedScope<'_>> = Vec::new();
    let mut by_start: FxHashMap<usize, usize> = FxHashMap::default();
    for entry in scopes {
        let (Some(deepest), Some(first_report)) = (entry.deepest, entry.first_report) else {
            continue;
        };
        let start = entry.scope.start_byte();
        match by_start.get(&start).copied() {
            None => {
                by_start.insert(start, merged.len());
                merged.push(MergedScope {
                    scope: entry.scope,
                    depth: entry.depth,
                    node: deepest,
                    first_report,
                });
            }
            Some(index) => {
                let previous = &mut merged[index];
                let scope = if first_report < previous.first_report {
                    entry.scope
                } else {
                    previous.scope
                };
                let (depth, node) = if better_candidate(entry.depth, deepest, previous.depth, previous.node) {
                    (entry.depth, deepest)
                } else {
                    (previous.depth, previous.node)
                };
                previous.scope = scope;
                previous.depth = depth;
                previous.node = node;
                previous.first_report = previous.first_report.min(first_report);
            }
        }
    }
    merged
}

fn check_nesting(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.nodes_of(LEVEL_KINDS).len() <= NESTING_LIMIT.target {
        return Vec::new();
    }
    let limit = NESTING_LIMIT.describe();
    let mut findings = Vec::new();
    for entry in merge_scopes(scan_depths(parsed)) {
        let Some(severity) = NESTING_LIMIT.severity_for(entry.depth) else {
            continue;
        };
        let name = if entry.scope.parent().is_none() {
            "module level code".to_string()
        } else {
            format!("function '{}'", parsed.function_name(entry.scope))
        };
        let message = format!(
            "{name} nests {} levels deep ({limit}); invert checks into guard clauses or extract the deepest block \
             into a named helper — do NOT flatten into nested ternaries or inline IIFEs",
            entry.depth
        );
        findings.push(Finding::code(
            &parsed.path,
            line_of(entry.node),
            CHECK_ID,
            severity,
            message,
        ));
    }
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Nesting Depth",
    summary: "Control-flow nesting depth per function (target 2, hard limit 3); else-if adds no level, a \
              comprehension or lambda adds one.",
    languages: CheckLanguages::All,
    run: check_nesting,
};
