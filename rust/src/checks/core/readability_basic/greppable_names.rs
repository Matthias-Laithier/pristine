use std::sync::LazyLock;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{compact_str, subtree_nodes};
use crate::syntax::{Language, ParsedFile, line_of, named_children};

pub const CHECK_ID: &str = "STR-11";

const ATTR_LOOKUP_TOKENS: &[&str] = &["getattr", "setattr", "hasattr", "delattr"];
const PYTHON_CALLEE_KINDS: &[&str] = &["identifier", "attribute"];
const SCRIPT_CALLEE_KINDS: &[&str] = &["import", "identifier", "member_expression"];
const BUILT_STRING_KINDS: &[&str] = &["binary_operator", "binary_expression", "template_string"];
const ENTRY_POINT_STEMS: &[&str] = &["index", "__init__"];

const LOOKUP_FIX: &str = "name the target literally, or map each value to its target in a dict literal (STR-8)";
const WILDCARD_FIX: &str = "import each name you use from the module that defines it";
const REEXPORT_FIX: &str = "import from the defining module; only a package entry point such as index.ts re-exports";

static LOOKUP_NAME_POSITIONS: LazyLock<FxHashMap<&'static str, usize>> = LazyLock::new(|| {
    FxHashMap::from_iter([
        ("getattr", 1),
        ("setattr", 1),
        ("hasattr", 1),
        ("delattr", 1),
        ("importlib.import_module", 0),
        ("import_module", 0),
        ("__import__", 0),
    ])
});

fn is_built_string(node: Node<'_>) -> bool {
    match node.kind() {
        "string" => named_children(node).iter().any(|child| child.kind() == "interpolation"),
        "template_string" => named_children(node)
            .iter()
            .any(|child| child.kind() == "template_substitution"),
        _ => {
            if !BUILT_STRING_KINDS.contains(&node.kind()) {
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
    }
}

fn loads_data(text: &str, target: Node<'_>) -> bool {
    subtree_nodes(target).iter().any(|child| {
        matches!(child.kind(), "string_content" | "string_fragment")
            && crate::syntax::node_text(text, *child).contains(".json")
    })
}

fn lookup_finding(parsed: &ParsedFile, node: Node<'_>, callee: &str, position: usize) -> Option<Finding> {
    let arguments = node.child_by_field_name("arguments")?;
    let children = named_children(arguments);
    let target = *children.get(position)?;
    if !is_built_string(target) {
        return None;
    }
    if callee == "import" && loads_data(&parsed.text, target) {
        return None;
    }
    let message = format!("'{callee}' looks up a name built at runtime, which no search can find; {LOOKUP_FIX}");
    Some(Finding::code(
        &parsed.path,
        line_of(node),
        CHECK_ID,
        Severity::Warning,
        message,
    ))
}

fn dynamic_import_lookups(parsed: &ParsedFile, imports: &[Node<'_>]) -> Vec<Finding> {
    let mut findings = Vec::new();
    for import in imports {
        let Some(node) = import.parent() else {
            continue;
        };
        if node.kind() != "call_expression" {
            continue;
        }
        if let Some(finding) = lookup_finding(parsed, node, "import", 0) {
            findings.push(finding);
        }
    }
    findings
}

fn has_lookup_token(text: &str) -> bool {
    if text.contains("attr") && ATTR_LOOKUP_TOKENS.iter().any(|token| text.contains(token)) {
        return true;
    }
    text.contains("import_") && (text.contains("import_module") || text.contains("__import__"))
}

fn dynamic_lookups(parsed: &ParsedFile, call_kind: &str) -> Vec<Finding> {
    if !parsed.has_kind(call_kind) {
        return Vec::new();
    }
    let calls = parsed.nodes_of(&[call_kind]);
    let has_lookup = has_lookup_token(&parsed.text);
    if call_kind == "call_expression" && !has_lookup {
        if parsed.has_kind("import") {
            return dynamic_import_lookups(parsed, &parsed.nodes_of(&["import"]));
        }
        return Vec::new();
    }
    if !has_lookup {
        return Vec::new();
    }
    let callee_kinds = if call_kind == "call" {
        PYTHON_CALLEE_KINDS
    } else {
        SCRIPT_CALLEE_KINDS
    };
    let mut findings = Vec::new();
    for node in calls {
        let Some(function) = node.child_by_field_name("function") else {
            continue;
        };
        if !callee_kinds.contains(&function.kind()) {
            continue;
        }
        let callee = compact_str(parsed.node_text(function));
        let position = LOOKUP_NAME_POSITIONS
            .get(callee.as_ref())
            .copied()
            .or_else(|| (callee == "import").then_some(0));
        if let Some(position) = position
            && let Some(finding) = lookup_finding(parsed, node, callee.as_ref(), position)
        {
            findings.push(finding);
        }
    }
    findings
}

fn script_reexports(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.has_kind("export_statement") || !parsed.text.contains("from") {
        return Vec::new();
    }
    let stem = parsed
        .pure_path()
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.split('.').next().unwrap_or(""))
        .unwrap_or("");
    if ENTRY_POINT_STEMS.contains(&stem) {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for node in named_children(parsed.root()) {
        if node.kind() == "export_statement" && node.child_by_field_name("source").is_some() {
            findings.push(Finding::code(
                &parsed.path,
                line_of(node),
                CHECK_ID,
                Severity::Warning,
                format!("re-export; {REEXPORT_FIX}"),
            ));
        }
    }
    findings
}

fn check_greppable_names(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language == Language::Python {
        let mut findings = dynamic_lookups(parsed, "call");
        for node in parsed.nodes_of(&["wildcard_import"]) {
            findings.push(Finding::code(
                &parsed.path,
                line_of(node),
                CHECK_ID,
                Severity::Error,
                format!("wildcard import; {WILDCARD_FIX}"),
            ));
        }
        return findings;
    }
    if parsed.language.is_script() {
        let mut findings = dynamic_lookups(parsed, "call_expression");
        findings.extend(script_reexports(parsed));
        return findings;
    }
    Vec::new()
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Dynamic Names and Wildcard Imports",
    summary: "Python and TypeScript: attribute and module lookups by a name built from a string template or \
              concatenation, wildcard imports, and TypeScript re-exports outside a package entry point.",
    languages: CheckLanguages::All,
    run: check_greppable_names,
};
