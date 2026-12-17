use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use super::super::common::{Bindings, callee_of, children, finding, qualified_callee, tail};
use super::CHECK_ID;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;
use crate::syntax::parsing::line_of;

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

static UPPER_CONSTANT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A_*[A-Z][A-Z0-9_]*\z").expect("valid upper constant regex"));

fn is_mutable_value(parsed: &ParsedFile, node: Option<Node<'_>>, bindings: &Bindings) -> bool {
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
    let qualified = qualified_callee(raw.as_ref(), bindings);
    MUTABLE_CALLS.contains(&raw.as_ref()) || qualified.as_deref().is_some_and(|name| MUTABLE_CALLS.contains(&name))
}

fn is_dataclass_decorator(parsed: &ParsedFile, child: Node<'_>) -> bool {
    if child.kind() != "decorator" || child.named_child_count() == 0 {
        return false;
    }
    let Some(expression) = child.named_child(0) else {
        return false;
    };
    let raw = if expression.kind() == "call" {
        callee_of(parsed, expression)
    } else {
        parsed.node_text(expression).into()
    };
    tail(raw.as_ref()) == "dataclass"
}

fn is_dataclass(parsed: &ParsedFile, class: Node<'_>) -> bool {
    class.parent().is_some_and(|parent| {
        parent.kind() == "decorated_definition"
            && children(parent)
                .into_iter()
                .any(|child| is_dataclass_decorator(parsed, child))
    })
}

fn has_exempt_class_base(parsed: &ParsedFile, class: Node<'_>) -> bool {
    class.child_by_field_name("superclasses").is_some_and(|bases| {
        children(bases).into_iter().any(|child| {
            let target = if child.kind() == "subscript" {
                child.child_by_field_name("value").unwrap_or(child)
            } else {
                child
            };
            EXEMPT_CLASS_BASES.contains(&tail(parsed.node_text(target)))
        })
    })
}

fn has_annotation_head(parsed: &ParsedFile, annotation: Option<Node<'_>>, heads: &[&str]) -> bool {
    let Some(annotation) = annotation else {
        return false;
    };
    let inner = if annotation.kind() == "type" && annotation.named_child_count() > 0 {
        annotation.named_child(0).unwrap_or(annotation)
    } else {
        annotation
    };
    let head = if matches!(inner.kind(), "subscript" | "generic_type") && inner.named_child_count() > 0 {
        inner.child_by_field_name("value").or_else(|| inner.named_child(0))
    } else {
        Some(inner)
    };
    head.is_some_and(|head| heads.contains(&tail(parsed.node_text(head))))
}

fn is_dunder_or_ctypes_name(name: &str) -> bool {
    name.starts_with('_') && name.ends_with('_') && !name.trim_matches('_').is_empty()
}

fn mutable_default_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    let mut findings = Vec::new();
    for parameter in parsed.nodes_of(&["default_parameter", "typed_default_parameter"]) {
        if !is_mutable_value(parsed, parameter.child_by_field_name("value"), bindings) {
            continue;
        }
        let name = parameter
            .child_by_field_name("name")
            .map(|node| parsed.node_text(node))
            .filter(|name| !name.is_empty())
            .unwrap_or("<param>");
        findings.push(finding(
            parsed,
            CHECK_ID,
            line_of(parameter),
            Severity::Error,
            format!(
                "mutable default argument for parameter '{name}'; default to None and initialize inside the function"
            ),
        ));
    }
    findings
}

fn class_statement_finding(
    parsed: &ParsedFile,
    bindings: &Bindings,
    statement: Node<'_>,
    dataclass: bool,
) -> Option<Finding> {
    let assignment = if statement.kind() == "assignment" {
        Some(statement)
    } else if statement.kind() == "expression_statement" && statement.named_child_count() == 1 {
        statement.named_child(0)
    } else {
        None
    }?;
    if assignment.kind() != "assignment" {
        return None;
    }
    let left = assignment.child_by_field_name("left")?;
    let annotation = assignment.child_by_field_name("type");
    if left.kind() != "identifier"
        || has_annotation_head(parsed, annotation, CLASS_CONSTANT_ANNOTATIONS)
        || !is_mutable_value(parsed, assignment.child_by_field_name("right"), bindings)
    {
        return None;
    }
    let name = parsed.node_text(left);
    if dataclass {
        return Some(finding(
            parsed,
            CHECK_ID,
            line_of(assignment),
            Severity::Error,
            format!("mutable default on dataclass field '{name}'; use field(default_factory=...)"),
        ));
    }
    if UPPER_CONSTANT.is_match(name)
        || is_dunder_or_ctypes_name(name)
        || has_annotation_head(parsed, annotation, READ_ONLY_COLLECTION_ANNOTATIONS)
    {
        return None;
    }
    Some(finding(
        parsed,
        CHECK_ID,
        line_of(assignment),
        Severity::Warning,
        format!(
            "mutable class attribute '{name}' is shared across instances; initialize in __init__ or annotate with ClassVar"
        ),
    ))
}

fn class_attribute_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    let mut findings = Vec::new();
    for class in parsed.nodes_of(&["class_definition"]) {
        let Some(body) = class.child_by_field_name("body") else {
            continue;
        };
        let dataclass = is_dataclass(parsed, class);
        if !dataclass && has_exempt_class_base(parsed, class) {
            continue;
        }
        for statement in children(body) {
            if let Some(finding) = class_statement_finding(parsed, bindings, statement, dataclass) {
                findings.push(finding);
            }
        }
    }
    findings
}

pub(super) fn core_trap_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    if parsed.is_test {
        return Vec::new();
    }
    let mut findings = mutable_default_findings(parsed, bindings);
    findings.extend(class_attribute_findings(parsed, bindings));
    findings
}
