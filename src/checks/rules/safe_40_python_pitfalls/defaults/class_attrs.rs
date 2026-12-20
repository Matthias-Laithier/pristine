use tree_sitter::Node;

use super::super::common::{Bindings, base_name, error, expression_head, tail, warning};
use super::is_mutable_value;
use crate::reports::findings::Finding;
use crate::syntax::parsing::line_of;
use crate::syntax::{ParsedFile, named_children};

const CHECK_ID: &str = "SAFE-40";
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
    if !parsed.text.contains("dataclass") {
        return false;
    }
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

fn class_body_findings(
    parsed: &ParsedFile,
    bindings: &Bindings,
    body: Node<'_>,
    dataclass: bool,
    findings: &mut Vec<Finding>,
) {
    let mut cursor = body.walk();
    for statement in body.named_children(&mut cursor) {
        if let Some(found) = class_statement_finding(parsed, bindings, statement, dataclass) {
            findings.push(found);
        }
    }
}

pub(in super::super) fn class_attribute_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    if parsed.is_test || !parsed.text.contains("class") {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for class in parsed.nodes_of(&["class_definition"]) {
        let Some(body) = class.child_by_field_name("body") else {
            continue;
        };
        let dataclass = is_dataclass(parsed, class);
        if dataclass || !has_exempt_base(parsed, class) {
            class_body_findings(parsed, bindings, body, dataclass, &mut findings);
        }
    }
    findings
}
