use tree_sitter::Node;

use super::super::common::{Bindings, base_name, callee_of, error, expression_head, qualified_callee, tail, warning};
use crate::reports::findings::Finding;
use crate::syntax::parsing::line_of;
use crate::syntax::{ParsedFile, named_children};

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
const EXEMPT_CLASS_BASES: &[&str] = &[
    "BaseModel",
    "BaseSettings",
    "TypedDict",
    "Enum",
    "StrEnum",
    "IntEnum",
    "Flag",
    "IntFlag",
    "NamedTuple",
    "Protocol",
];
const CLASS_CONSTANT_ANNOTATIONS: &[&str] = &["ClassVar", "Final"];
const READ_ONLY_COLLECTION_ANNOTATIONS: &[&str] = &["Mapping", "Sequence", "Collection", "AbstractSet", "Iterable"];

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

pub(super) fn mutable_default_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    if parsed.is_test || (!parsed.text.contains("def") && !parsed.text.contains("lambda")) {
        return Vec::new();
    }
    parsed
        .nodes_of(&["default_parameter", "typed_default_parameter"])
        .into_iter()
        .filter(|parameter| is_mutable_value(parsed, parameter.child_by_field_name("value"), bindings))
        .map(|parameter| {
            let name = parameter
                .child_by_field_name("name")
                .map_or("", |node| parsed.node_text(node));
            let name = if name.is_empty() { "<param>" } else { name };
            let message = format!(
                "mutable default argument for parameter '{name}'; default to None and initialize inside the function"
            );
            error(parsed, CHECK_ID, line_of(parameter), message)
        })
        .collect()
}

fn has_annotation_head(parsed: &ParsedFile, annotation: Option<Node<'_>>, heads: &[&str]) -> bool {
    let Some(annotation) = annotation else {
        return false;
    };
    let inner = match annotation.kind() {
        "type" => annotation.named_child(0).unwrap_or(annotation),
        _ => annotation,
    };
    let head = if matches!(inner.kind(), "subscript" | "generic_type") {
        inner.child_by_field_name("value").or_else(|| inner.named_child(0))
    } else {
        Some(inner)
    };
    head.is_some_and(|head| heads.contains(&tail(parsed.node_text(head))))
}

fn is_dataclass_decorator(parsed: &ParsedFile, child: Node<'_>) -> bool {
    child
        .named_child(0)
        .filter(|_| child.kind() == "decorator")
        .is_some_and(|expression| tail(expression_head(parsed, expression).as_ref()) == "dataclass")
}

fn has_exempt_base(parsed: &ParsedFile, class: Node<'_>) -> bool {
    class.child_by_field_name("superclasses").is_some_and(|bases| {
        named_children(bases)
            .into_iter()
            .any(|child| EXEMPT_CLASS_BASES.contains(&base_name(parsed, child)))
    })
}

fn is_dataclass(parsed: &ParsedFile, class: Node<'_>) -> bool {
    let parent = class.parent().filter(|parent| parent.kind() == "decorated_definition");
    parent.is_some_and(|parent| {
        named_children(parent)
            .into_iter()
            .any(|child| is_dataclass_decorator(parsed, child))
    })
}

fn mutable_class_assignment<'tree>(
    parsed: &ParsedFile,
    bindings: &Bindings,
    statement: Node<'tree>,
) -> Option<Node<'tree>> {
    let assignment = match statement.kind() {
        "assignment" => statement,
        "expression_statement" => statement.named_child(0).filter(|inner| inner.kind() == "assignment")?,
        _ => return None,
    };
    let constant = has_annotation_head(
        parsed,
        assignment.child_by_field_name("type"),
        CLASS_CONSTANT_ANNOTATIONS,
    );
    let left = assignment.child_by_field_name("left")?;
    if left.kind() != "identifier" || constant {
        return None;
    }
    is_mutable_value(parsed, assignment.child_by_field_name("right"), bindings).then_some(assignment)
}
fn dataclass_finding(parsed: &ParsedFile, assignment: Node<'_>, name: &str) -> Finding {
    let message = format!("mutable default on dataclass field '{name}'; use field(default_factory=...)");
    error(parsed, CHECK_ID, line_of(assignment), message)
}
fn class_statement_finding(
    parsed: &ParsedFile,
    bindings: &Bindings,
    statement: Node<'_>,
    dataclass: bool,
) -> Option<Finding> {
    let assignment = mutable_class_assignment(parsed, bindings, statement)?;
    let name = parsed.node_text(assignment.child_by_field_name("left")?);
    if dataclass {
        return Some(dataclass_finding(parsed, assignment, name));
    }
    let read_only = has_annotation_head(
        parsed,
        assignment.child_by_field_name("type"),
        READ_ONLY_COLLECTION_ANNOTATIONS,
    );
    let bare = name.trim_start_matches('_');
    let upper = bare.starts_with(|first: char| first.is_ascii_uppercase())
        && bare
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_');
    let ctypes = name.starts_with('_') && name.ends_with('_') && !name.trim_matches('_').is_empty();
    if upper || ctypes || read_only {
        return None;
    }
    let message = format!(
        "mutable class attribute '{name}' is shared across instances; initialize in __init__ or annotate with ClassVar"
    );
    Some(warning(parsed, CHECK_ID, line_of(assignment), message))
}

pub(super) fn class_attribute_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    if parsed.is_test || !parsed.text.contains("class") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["class_definition"])
        .into_iter()
        .filter_map(|class| {
            let body = class.child_by_field_name("body")?;
            let dataclass = is_dataclass(parsed, class);
            if !dataclass && has_exempt_base(parsed, class) {
                return None;
            }
            Some(
                named_children(body)
                    .into_iter()
                    .filter_map(|statement| class_statement_finding(parsed, bindings, statement, dataclass))
                    .collect::<Vec<_>>(),
            )
        })
        .flatten()
        .collect()
}
