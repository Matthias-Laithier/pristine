mod class_attrs;

use tree_sitter::Node;

use super::common::{Bindings, callee_of, error, qualified_callee};
use crate::reports::findings::Finding;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::parsing::line_of;
use crate::syntax::{Language, ParsedFile};

pub(super) use class_attrs::class_attribute_findings;

const CHECK_ID: &str = "SAFE-40";
const MUTABLE_LITERAL_KINDS: &[&str] = &[
    "list",
    "dictionary",
    "set",
    "list_comprehension",
    "dictionary_comprehension",
    "set_comprehension",
];
const MUTABLE_CALLS: &[&str] = &[
    "list",
    "dict",
    "set",
    "bytearray",
    "defaultdict",
    "deque",
    "collections.defaultdict",
    "collections.deque",
    "Counter",
    "collections.Counter",
    "OrderedDict",
    "collections.OrderedDict",
];

pub(super) fn is_mutable_value(parsed: &ParsedFile, node: Option<Node<'_>>, bindings: &Bindings) -> bool {
    let Some(node) = node else {
        return false;
    };
    if MUTABLE_LITERAL_KINDS.contains(&node.kind()) {
        return true;
    }
    if node.kind() != "call" {
        return false;
    }
    let raw = callee_of(parsed, node);
    MUTABLE_CALLS.contains(&raw.as_ref())
        || qualified_callee(raw.as_ref(), bindings).is_some_and(|name| MUTABLE_CALLS.contains(&name.as_str()))
}

pub(super) fn mutable_default_findings(
    parsed: &ParsedFile,
    bindings: &Bindings,
    parameters: &[Node<'_>],
) -> Vec<Finding> {
    if parameters.is_empty() {
        return Vec::new();
    }
    let fields = field_ids(Language::Python);
    parameters
        .iter()
        .copied()
        .filter(|parameter| is_mutable_value(parsed, child_by_field_id(*parameter, fields.value), bindings))
        .map(|parameter| {
            let name = child_by_field_id(parameter, fields.name).map_or("", |node| parsed.node_text(node));
            let name = if name.is_empty() { "<param>" } else { name };
            let message = format!(
                "mutable default argument for parameter '{name}'; default to None and initialize inside the function"
            );
            error(parsed, CHECK_ID, line_of(parameter), message)
        })
        .collect()
}
