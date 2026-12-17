use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::checks::definitions::FileCheck;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{is_docstring, unwrapped};
use crate::syntax::{Language, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "DEP-1";
const MIN_BEHAVIOR_STATEMENTS: usize = 2;
const MIN_CLASSES: usize = 2;
const MESSAGE: &str = "class '{name}' subclasses concrete '{base}' and overrides '{method}'; wrap the base in a new class that delegates to it";
const SCRIPT_CLASS_KINDS: &[&str] = &["class_declaration", "abstract_class_declaration"];
pub(crate) const ALL_SCRIPT_CLASSES: &[&str] = &["class_declaration", "class", "abstract_class_declaration"];
const STUB_KINDS: &[&str] = &["pass_statement", "ellipsis", "raise_statement"];
const EMPTY_VALUES: &[&str] = &[
    "none",
    "list",
    "dictionary",
    "tuple",
    "true",
    "false",
    "string",
    "integer",
];
const CONSTANT_KINDS: &[&str] = &["null", "true", "false", "number", "string", "array", "object"];
const EXCLUDED_METHOD_MODS: &[&str] = &[
    "static",
    "get",
    "set",
    "decorator",
    "accessibility_modifier",
    "abstract",
];
const ABSTRACT_MEMBERS: &[&str] = &["abstract_method_signature", "method_signature", "decorator"];

static EXTENSION_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"_|.*(Base|Mixin|Abstract|Interface|Protocol|Default)").expect("valid extension name regex")
});
static DUNDER_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\A__\w+__\z").expect("valid dunder name regex"));

pub(crate) fn children<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).collect()
}

fn extension_name(name: &str) -> bool {
    EXTENSION_NAME.find(name).is_some_and(|found| found.start() == 0)
}

fn dunder_name(name: &str) -> bool {
    DUNDER_NAME.is_match(name)
}

pub(crate) fn module_classes<'a>(parsed: &'a ParsedFile, kinds: &[&str]) -> HashMap<String, Node<'a>> {
    named_children(parsed.root())
        .into_iter()
        .map(unwrapped)
        .filter(|node| kinds.contains(&node.kind()))
        .map(|node| {
            let name = node
                .child_by_field_name("name")
                .map(|found| parsed.node_text(found))
                .unwrap_or("")
                .to_string();
            (name, node)
        })
        .collect()
}

pub(crate) fn base_name(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    let holder = named_children(node)
        .into_iter()
        .find(|child| child.kind() == "class_heritage")?;
    let clauses: Vec<_> = named_children(holder)
        .into_iter()
        .filter(|child| matches!(child.kind(), "extends_clause" | "identifier"))
        .collect();
    if clauses.len() != 1 {
        return None;
    }
    let clause = clauses[0];
    if clause.kind() == "identifier" {
        return Some(parsed.node_text(clause).to_string());
    }
    let value = clause.child_by_field_name("value")?;
    (value.kind() == "identifier").then(|| parsed.node_text(value).to_string())
}

pub(crate) fn body_children<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    node.child_by_field_name("body").map_or_else(Vec::new, |body| {
        named_children(body)
            .into_iter()
            .filter(|child| child.kind() != "comment")
            .collect()
    })
}

pub(crate) fn plain_header(node: Node<'_>) -> bool {
    node.kind() == "class_declaration"
        && !named_children(node)
            .iter()
            .any(|child| matches!(child.kind(), "class_heritage" | "decorator"))
        && node.child_by_field_name("type_parameters").is_none()
        && !node
            .parent()
            .is_some_and(|parent| named_children(parent).iter().any(|child| child.kind() == "decorator"))
}

fn is_stub(body: &[Node<'_>], stub_kinds: &[&str], empty_values: &[&str], allow_bare: bool) -> bool {
    if body.len() != 1 {
        return body.is_empty();
    }
    let statement = body[0];
    let inner = named_children(statement).first().copied();
    let constant_return =
        statement.kind() == "return_statement" && inner.is_none_or(|node| empty_values.contains(&node.kind()));
    let bare = allow_bare
        && statement.kind() == "expression_statement"
        && inner.is_some_and(|node| stub_kinds.contains(&node.kind()));
    stub_kinds.contains(&statement.kind()) || constant_return || bare
}

fn py_bases(parsed: &ParsedFile, node: Node<'_>) -> Vec<String> {
    node.child_by_field_name("superclasses").map_or_else(Vec::new, |bases| {
        named_children(bases)
            .into_iter()
            .map(|base| parsed.node_text(base).to_string())
            .collect()
    })
}

fn py_methods<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> HashMap<String, Node<'a>> {
    let Some(body) = node.child_by_field_name("body") else {
        return HashMap::new();
    };
    named_children(body)
        .into_iter()
        .map(unwrapped)
        .filter_map(|method| {
            let name = method
                .child_by_field_name("name")
                .map(|found| parsed.node_text(found))
                .unwrap_or("");
            (method.kind() == "function_definition" && !dunder_name(name)).then(|| (name.to_string(), method))
        })
        .collect()
}

pub(crate) fn python_docstring(node: Node<'_>) -> bool {
    if is_docstring(node) {
        return true;
    }
    let statement = if node.kind() == "expression_statement" {
        Some(node)
    } else if node.kind() == "string" {
        node.parent().filter(|parent| parent.kind() == "expression_statement")
    } else {
        None
    };
    let Some(statement) = statement else {
        return false;
    };
    let children = named_children(statement);
    if children.len() != 1 || children[0].kind() != "string" {
        return false;
    }
    statement.parent().is_some_and(|container| {
        matches!(container.kind(), "module" | "block") && named_children(container).first() == Some(&statement)
    })
}

fn py_statements<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    node.child_by_field_name("body").map_or_else(Vec::new, |body| {
        named_children(body)
            .into_iter()
            .filter(|node| !python_docstring(*node))
            .collect()
    })
}

fn py_concrete(parsed: &ParsedFile, node: Node<'_>, name: &str) -> bool {
    if !py_bases(parsed, node).iter().all(|base| base == "object")
        || node.child_by_field_name("type_parameters").is_some()
    {
        return false;
    }
    if extension_name(name)
        || node
            .parent()
            .is_some_and(|parent| parent.kind() == "decorated_definition")
    {
        return false;
    }
    if crate::syntax::parsing::subtree_nodes(node)
        .iter()
        .any(|node| node.kind() == "decorator" && parsed.node_text(*node).contains("abstractmethod"))
    {
        return false;
    }
    !py_methods(parsed, node)
        .values()
        .any(|method| is_stub(&py_statements(*method), STUB_KINDS, EMPTY_VALUES, true))
}

fn js_methods<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> HashMap<String, Node<'a>> {
    body_children(node)
        .into_iter()
        .filter(|member| member.kind() == "method_definition")
        .filter_map(|member| {
            let name = member.child_by_field_name("name")?;
            (name.kind() == "property_identifier"
                && parsed.node_text(name) != "constructor"
                && !children(member)
                    .iter()
                    .any(|child| EXCLUDED_METHOD_MODS.contains(&child.kind())))
            .then(|| (parsed.node_text(name).to_string(), member))
        })
        .collect()
}

fn js_concrete(parsed: &ParsedFile, node: Node<'_>, name: &str) -> bool {
    if !plain_header(node) || extension_name(name) {
        return false;
    }
    if crate::syntax::parsing::subtree_nodes(node)
        .iter()
        .any(|node| node.kind() == "decorator")
        || body_children(node)
            .iter()
            .any(|member| ABSTRACT_MEMBERS.contains(&member.kind()))
    {
        return false;
    }
    !js_methods(parsed, node)
        .values()
        .any(|method| is_stub(&body_children(*method), &["throw_statement"], CONSTANT_KINDS, false))
}

fn methods<'a>(parsed: &'a ParsedFile, node: Node<'a>, script: bool) -> HashMap<String, Node<'a>> {
    if script {
        js_methods(parsed, node)
    } else {
        py_methods(parsed, node)
    }
}

fn statements<'a>(parsed: &ParsedFile, node: Node<'a>, script: bool) -> Vec<Node<'a>> {
    if script {
        let _ = parsed;
        body_children(node)
    } else {
        py_statements(node)
    }
}

fn concrete(parsed: &ParsedFile, node: Node<'_>, name: &str, script: bool) -> bool {
    if script {
        js_concrete(parsed, node, name)
    } else {
        py_concrete(parsed, node, name)
    }
}

fn report_overrides(
    parsed: &ParsedFile,
    classes: &HashMap<String, Node<'_>>,
    candidates: &[(String, Node<'_>, String)],
    counts: &HashMap<String, usize>,
    script: bool,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for (name, node, base) in candidates {
        if counts.get(base).copied().unwrap_or(0) != 1 {
            continue;
        }
        let Some(base_node) = classes.get(base).copied() else {
            continue;
        };
        if !concrete(parsed, base_node, base, script) {
            continue;
        }
        let inherited = methods(parsed, base_node, script);
        let overridden = methods(parsed, *node, script);
        let mut replaced: Vec<_> = overridden.keys().filter(|key| inherited.contains_key(*key)).collect();
        replaced.sort();
        let method = replaced.into_iter().find(|key| {
            inherited.get(*key).is_some_and(|inherited_method| {
                statements(parsed, *inherited_method, script).len() >= MIN_BEHAVIOR_STATEMENTS
            })
        });
        if let Some(method) = method {
            let message = MESSAGE
                .replace("{name}", name)
                .replace("{base}", base)
                .replace("{method}", method);
            findings.push(Finding::code(
                parsed.path.clone(),
                line_of(*node),
                CHECK_ID,
                Severity::Warning,
                message,
            ));
        }
    }
    findings
}

fn python_overrides(parsed: &ParsedFile) -> Vec<Finding> {
    let classes = module_classes(parsed, &["class_definition"]);
    if classes.len() < MIN_CLASSES {
        return Vec::new();
    }
    let bases_by_class: HashMap<_, _> = classes
        .iter()
        .map(|(name, node)| (name.clone(), py_bases(parsed, *node)))
        .collect();
    let mut counts = HashMap::new();
    for bases in bases_by_class.values() {
        for base in bases {
            *counts.entry(base.clone()).or_insert(0) += 1;
        }
    }
    let mut candidates: Vec<_> = bases_by_class
        .iter()
        .filter_map(|(name, bases)| {
            (bases.len() == 1 && classes.contains_key(&bases[0]))
                .then(|| (name.clone(), classes[name], bases[0].clone()))
        })
        .collect();
    candidates.sort_by_key(|(_, node, _)| node.start_byte());
    report_overrides(parsed, &classes, &candidates, &counts, false)
}

fn script_overrides(parsed: &ParsedFile) -> Vec<Finding> {
    let classes = module_classes(parsed, SCRIPT_CLASS_KINDS);
    if classes.len() < MIN_CLASSES {
        return Vec::new();
    }
    let mut candidates: Vec<_> = classes
        .iter()
        .filter_map(|(name, node)| {
            let base = base_name(parsed, *node)?;
            classes.contains_key(&base).then(|| (name.clone(), *node, base))
        })
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    candidates.sort_by_key(|(_, node, _)| node.start_byte());
    let mut counts = HashMap::new();
    for node in parsed.nodes_of(ALL_SCRIPT_CLASSES) {
        if let Some(base) = base_name(parsed, node) {
            *counts.entry(base).or_insert(0) += 1;
        }
    }
    report_overrides(parsed, &classes, &candidates, &counts, true)
}

pub fn check_concrete_inheritance(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test {
        return Vec::new();
    }
    match parsed.language {
        Language::Python if parsed.text.contains("class ") => python_overrides(parsed),
        language if language.is_script() && parsed.text.contains("extends") => script_overrides(parsed),
        _ => Vec::new(),
    }
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Concrete Inheritance Overrides",
    summary: "Python classes outside tests whose only base is a plain concrete class of the same module, one with no bases, decorators, abstract or stub methods, extension name, or other subclass there, and that override one of its methods that holds at least two statements. JS/TS: the same single-variant override heuristic for plain same-module classes.",
    languages: crate::checks::definitions::CheckLanguages::All,
    run: check_concrete_inheritance,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn findings(path: &str, source: &str, language: Language) -> Vec<Finding> {
        let parsed = ParsedFile::parse(
            path.to_string(),
            language,
            source.to_string(),
            path.starts_with("tests/"),
        )
        .expect("parse fixture");
        check_concrete_inheritance(&parsed)
    }

    const STORAGE: &str = "class FileStorage:\n    def __init__(self, root):\n        self.root = root\n\n    def save(self, name, data):\n        path = self.root / name\n        path.write_bytes(data)\n";
    const VARIANT: &str = "\n\nclass EncryptedFileStorage(FileStorage):\n    def save(self, name, data):\n        super().save(name, data)\n";

    #[test]
    fn reports_python_concrete_override() {
        let found = findings("storage.py", &format!("{STORAGE}{VARIANT}"), Language::Python);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].line, 10);
        assert_eq!(found[0].severity, Severity::Warning);
        assert_eq!(
            found[0].message,
            "class 'EncryptedFileStorage' subclasses concrete 'FileStorage' and overrides 'save'; wrap the base in a new class that delegates to it"
        );
    }

    #[test]
    fn keeps_designed_python_extensions_and_tests() {
        let based = format!("{}{}", STORAGE.replace("FileStorage:", "FileStorage(Store):"), VARIANT);
        assert!(findings("storage.py", &based, Language::Python).is_empty());
        let several = format!(
            "{STORAGE}{VARIANT}{}",
            VARIANT.replace("EncryptedFileStorage", "ZippedFileStorage")
        );
        assert!(findings("storage.py", &several, Language::Python).is_empty());
        assert!(findings("tests/storage.py", &format!("{STORAGE}{VARIANT}"), Language::Python).is_empty());
    }

    #[test]
    fn reports_script_override_and_keeps_uncertain_inheritance() {
        let base = "class Ledger { settle(order) { const total = order.total; return total; } }\n";
        let variant = "class Paid extends Ledger { settle(order) { return order.paid; } }\n";
        let found = findings("ledger.ts", &format!("{base}{variant}"), Language::TypeScript);
        assert_eq!(found.iter().map(|finding| finding.line).collect::<Vec<_>>(), [2]);
        let multiple = format!("{base}{variant}class Other extends Ledger {{}}\n");
        assert!(findings("ledger.ts", &multiple, Language::TypeScript).is_empty());
    }
}
