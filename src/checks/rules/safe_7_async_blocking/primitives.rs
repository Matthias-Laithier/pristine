use std::collections::HashMap;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::checks::boundaries::execution_a::common::{self, compact};
use crate::syntax::parsing::owned_nodes;
use crate::syntax::python_calls::qualified_callee;
use crate::syntax::python_scopes::parameter_groups;
use crate::syntax::{ParsedFile, named_children};

type PythonBindings = HashMap<String, String>;

const LOCK_TARGETS: &[&str] = &[
    "threading.Lock",
    "threading.RLock",
    "threading.Semaphore",
    "threading.BoundedSemaphore",
];
const QUEUE_TARGETS: &[&str] = &[
    "queue.Queue",
    "queue.LifoQueue",
    "queue.PriorityQueue",
    "queue.SimpleQueue",
];
const FUTURE_TARGETS: &[&str] = &["concurrent.futures.Future", "concurrent.futures._base.Future"];
const SCOPE_BREAK: &[&str] = &["function_definition", "lambda", "class_definition"];

#[derive(Clone, Default)]
pub struct Primitives(FxHashMap<String, u8>);

impl Primitives {
    pub(super) fn merge(&self, other: &Self) -> Self {
        let mut merged = self.clone();
        for (name, kinds) in &other.0 {
            *merged.0.entry(name.clone()).or_default() |= *kinds;
        }
        merged
    }
}

fn classify_target(target: &str, primitives: &mut Primitives, name: &str) {
    let kind = if LOCK_TARGETS.contains(&target) {
        1
    } else if QUEUE_TARGETS.contains(&target) {
        2
    } else if FUTURE_TARGETS.contains(&target) {
        4
    } else {
        return;
    };
    *primitives.0.entry(name.to_string()).or_default() |= kind;
}

fn record_binding(
    parsed: &ParsedFile,
    name: &str,
    type_node: Option<Node<'_>>,
    rhs: Option<Node<'_>>,
    bindings: &PythonBindings,
    primitives: &mut Primitives,
) {
    if let Some(type_node) = type_node {
        let raw_type = compact(parsed, Some(type_node));
        let raw_type = raw_type.split('[').next().unwrap_or("");
        if let Some(resolved) = qualified_callee(raw_type, bindings) {
            classify_target(&resolved, primitives, name);
        }
    }
    if let Some(rhs) = rhs
        && rhs.kind() == "call"
    {
        let raw_call = compact(parsed, rhs.child_by_field_name("function"));
        if let Some(resolved) = qualified_callee(&raw_call, bindings) {
            classify_target(&resolved, primitives, name);
        }
    }
}

fn collect_assignments(parsed: &ParsedFile, body: Node<'_>, bindings: &PythonBindings, primitives: &mut Primitives) {
    for node in owned_nodes(body, SCOPE_BREAK)
        .into_iter()
        .filter(|node| node.kind() == "assignment")
    {
        let Some(left) = node
            .child_by_field_name("left")
            .filter(|left| left.kind() == "identifier")
        else {
            continue;
        };
        record_binding(
            parsed,
            parsed.node_text(left),
            node.child_by_field_name("type"),
            node.child_by_field_name("right"),
            bindings,
            primitives,
        );
    }
}

pub fn collect_primitives(parsed: &ParsedFile, scope: Node<'_>, bindings: &PythonBindings) -> Primitives {
    let mut primitives = Primitives::default();
    for (name, param) in parameter_groups(&parsed.text, scope) {
        record_binding(
            parsed,
            &name,
            param.child_by_field_name("type"),
            None,
            bindings,
            &mut primitives,
        );
    }
    let body = if scope.kind() == "function_definition" {
        scope.child_by_field_name("body")
    } else {
        Some(scope)
    };
    let Some(body) = body else {
        return primitives;
    };
    collect_assignments(parsed, body, bindings, &mut primitives);
    primitives
}

fn is_nonblocking_queue_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return false;
    };
    named_children(arguments).into_iter().any(|argument| {
        argument.kind() == "keyword_argument"
            && common::text(parsed, argument.child_by_field_name("name")) == "block"
            && common::text(parsed, argument.child_by_field_name("value")) == "False"
    })
}

pub fn is_blocking_primitive(parsed: &ParsedFile, call: Node<'_>, callee: &str, primitives: &Primitives) -> bool {
    let Some((receiver, method)) = callee.rsplit_once('.') else {
        return false;
    };
    let kinds = primitives.0.get(receiver).copied().unwrap_or(0);
    (kinds & 1 != 0 && method == "acquire")
        || (kinds & 2 != 0 && matches!(method, "get" | "put") && !is_nonblocking_queue_call(parsed, call))
        || (kinds & 4 != 0 && method == "result")
}
