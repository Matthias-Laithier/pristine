use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{compact_str, subtree_nodes};
use crate::syntax::{Language, ParsedFile, line_of, named_children};

mod rust;

pub(crate) use rust::rust_inside_test_code;

use rust::rust_wildcard_imports;

pub const CHECK_ID: &str = "STR-11";
const LOOKUP_FIX: &str = "name the target literally, or map each value to its target in a dict literal (STR-8)";
const WILDCARD_FIX: &str = "import each name you use from the module that defines it";
const REEXPORT_FIX: &str = "import from the defining module; only a package entry point such as index.ts re-exports";
const ATTR_LOOKUP_TOKENS: &[&str] = &["getattr", "setattr", "hasattr", "delattr"];
const PYTHON_CALLEE_KINDS: &[&str] = &["identifier", "attribute"];
const SCRIPT_CALLEE_KINDS: &[&str] = &["import", "identifier", "member_expression"];
const ENTRY_POINT_STEMS: &[&str] = &["index", "__init__"];

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Dynamic Names and Wildcard Imports",
    summary: concat!(
        "Python and TypeScript: attribute and module lookups by a name built from a string template or ",
        "concatenation, wildcard imports, and TypeScript re-exports outside a package entry point."
    ),
    languages: CheckLanguages::All,
    run: check_greppable_names,
};

fn finding(parsed: &ParsedFile, node: Node<'_>, severity: Severity, message: impl Into<String>) -> Finding {
    Finding::code(&parsed.path, line_of(node), CHECK_ID, severity, message)
}

pub(super) fn wildcard_finding(parsed: &ParsedFile, node: Node<'_>) -> Finding {
    finding(
        parsed,
        node,
        Severity::Error,
        format!("wildcard import; {WILDCARD_FIX}"),
    )
}

fn lookup_position(callee: &str) -> Option<usize> {
    match callee {
        "getattr" | "setattr" | "hasattr" | "delattr" => Some(1),
        "importlib.import_module" | "import_module" | "__import__" | "import" => Some(0),
        _ => None,
    }
}

fn is_built_string(node: Node<'_>) -> bool {
    if node.kind() == "string" {
        return named_children(node).iter().any(|child| child.kind() == "interpolation");
    }
    if node.kind() == "template_string" {
        return named_children(node)
            .iter()
            .any(|child| child.kind() == "template_substitution");
    }
    if !matches!(node.kind(), "binary_operator" | "binary_expression") {
        return false;
    }
    let is_text = named_children(node)
        .iter()
        .any(|child| matches!(child.kind(), "string" | "template_string"));
    let is_concat = (0..node.child_count()).any(|index| {
        node.child(index)
            .is_some_and(|child| !child.is_named() && child.kind() == "+")
    });
    is_concat && is_text
}

fn loads_data(text: &str, target: Node<'_>) -> bool {
    subtree_nodes(target).iter().any(|child| {
        matches!(child.kind(), "string_content" | "string_fragment")
            && crate::syntax::node_text(text, *child).contains(".json")
    })
}

fn lookup_finding(parsed: &ParsedFile, node: Node<'_>, callee: &str, position: usize) -> Option<Finding> {
    let arguments = node.child_by_field_name("arguments")?;
    let target = *named_children(arguments).get(position)?;
    if !is_built_string(target) || (callee == "import" && loads_data(&parsed.text, target)) {
        return None;
    }
    let message = format!("'{callee}' looks up a name built at runtime, which no search can find; {LOOKUP_FIX}");
    Some(finding(parsed, node, Severity::Warning, message))
}

fn call_lookup(parsed: &ParsedFile, node: Node<'_>, callee_kinds: &[&str]) -> Option<Finding> {
    let function = node.child_by_field_name("function")?;
    if !callee_kinds.contains(&function.kind()) {
        return None;
    }
    let callee = compact_str(parsed.node_text(function));
    let position = lookup_position(callee.as_ref())?;
    lookup_finding(parsed, node, callee.as_ref(), position)
}

fn has_lookup_token(text: &str) -> bool {
    (text.contains("attr") && ATTR_LOOKUP_TOKENS.iter().any(|token| text.contains(token)))
        || (text.contains("import_") && (text.contains("import_module") || text.contains("__import__")))
}

fn dynamic_import_lookups(parsed: &ParsedFile) -> Vec<Finding> {
    parsed
        .nodes_of(&["import"])
        .iter()
        .filter_map(|import| import.parent().filter(|node| node.kind() == "call_expression"))
        .filter_map(|call| lookup_finding(parsed, call, "import", 0))
        .collect()
}

fn dynamic_lookups(parsed: &ParsedFile, call_kind: &str) -> Vec<Finding> {
    if !parsed.has_kind(call_kind) {
        return Vec::new();
    }
    let has_lookup = has_lookup_token(&parsed.text);
    if !has_lookup {
        return if call_kind == "call_expression" && parsed.has_kind("import") {
            dynamic_import_lookups(parsed)
        } else {
            Vec::new()
        };
    }
    let callee_kinds = if call_kind == "call" {
        PYTHON_CALLEE_KINDS
    } else {
        SCRIPT_CALLEE_KINDS
    };
    parsed
        .nodes_of(&[call_kind])
        .into_iter()
        .filter_map(|node| call_lookup(parsed, node, callee_kinds))
        .collect()
}

fn script_reexports(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.has_kind("export_statement") || !parsed.text.contains("from") {
        return Vec::new();
    }
    let stem = parsed
        .pure_path()
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.split('.').next())
        .unwrap_or("");
    if ENTRY_POINT_STEMS.contains(&stem) {
        return Vec::new();
    }
    named_children(parsed.root())
        .into_iter()
        .filter(|node| node.kind() == "export_statement" && node.child_by_field_name("source").is_some())
        .map(|node| finding(parsed, node, Severity::Warning, format!("re-export; {REEXPORT_FIX}")))
        .collect()
}

fn check_greppable_names(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language == Language::Python {
        let mut findings = dynamic_lookups(parsed, "call");
        findings.extend(
            parsed
                .nodes_of(&["wildcard_import"])
                .into_iter()
                .map(|node| wildcard_finding(parsed, node)),
        );
        return findings;
    }
    if parsed.language.is_script() {
        let mut findings = dynamic_lookups(parsed, "call_expression");
        findings.extend(script_reexports(parsed));
        return findings;
    }
    if parsed.language.is_rust() {
        return rust_wildcard_imports(parsed);
    }
    Vec::new()
}
