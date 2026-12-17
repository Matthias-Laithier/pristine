use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use super::concrete_inheritance::{
    ALL_SCRIPT_CLASSES, base_name, body_children, children, module_classes, plain_header, python_docstring,
};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "DEP-2";
const METHOD_KIND: &str = "function_definition";
const METHOD_DECORATORS: &[&str] = &["staticmethod", "classmethod"];
const NEUTRAL_MEMBER_KINDS: &[&str] = &["pass_statement", "comment"];
const STUB_STATEMENT_KINDS: &[&str] = &["pass_statement", "raise_statement", "comment", "ellipsis"];
const SCRIPT_WRITE_KINDS: &[&str] = &[
    "assignment_expression",
    "augmented_assignment_expression",
    "update_expression",
    "unary_expression",
];
const MESSAGE: &str = "class '{name}' only groups functions that need no instance; make them module-level functions";

static DUNDER_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\A__\w+__\z").expect("valid dunder name regex"));
static TEST_CLASS_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\ATest\w*\z").expect("valid test class regex"));

fn py_extended_bases(parsed: &ParsedFile) -> HashSet<String> {
    parsed
        .nodes_of(&["class_definition"])
        .into_iter()
        .filter_map(|node| node.child_by_field_name("superclasses"))
        .flat_map(|holder| named_children(holder))
        .map(|base| {
            parsed
                .node_text(base)
                .rsplit_once('.')
                .map_or_else(|| parsed.node_text(base).to_string(), |(_, name)| name.to_string())
        })
        .collect()
}

fn python_stub_statement(node: Node<'_>) -> bool {
    STUB_STATEMENT_KINDS.contains(&node.kind())
        || python_docstring(node)
        || (node.kind() == "expression_statement"
            && named_children(node).len() == 1
            && named_children(node)
                .first()
                .is_some_and(|child| STUB_STATEMENT_KINDS.contains(&child.kind())))
}

fn py_free_method(parsed: &ParsedFile, method: Node<'_>, decorators: &HashSet<String>) -> bool {
    let Some(body) = method.child_by_field_name("body") else {
        return false;
    };
    let name = method
        .child_by_field_name("name")
        .map(|found| parsed.node_text(found))
        .unwrap_or("");
    if DUNDER_NAME.is_match(name) {
        return false;
    }
    if named_children(body)
        .iter()
        .all(|statement| python_stub_statement(*statement))
    {
        return false;
    }
    if decorators.contains("staticmethod") {
        return true;
    }
    let parameters = method.child_by_field_name("parameters");
    let mut first = parameters.and_then(|params| named_children(params).first().copied());
    if first.is_some_and(|node| node.kind() == "typed_parameter") {
        first = first.and_then(|node| named_children(node).first().copied());
    }
    let receiver = first
        .filter(|node| node.kind() == "identifier")
        .map(|node| parsed.node_text(node));
    decorators.contains("classmethod")
        && receiver.is_some_and(|receiver| {
            !crate::syntax::parsing::subtree_nodes(body)
                .iter()
                .any(|node| node.kind() == "identifier" && parsed.node_text(*node) == receiver)
        })
}

fn py_free_member(parsed: &ParsedFile, member: Node<'_>) -> bool {
    if member.kind() == METHOD_KIND {
        return py_free_method(parsed, member, &HashSet::new());
    }
    if member.kind() == "decorated_definition" {
        let method = member.child_by_field_name("definition");
        let decorators: HashSet<String> = named_children(member)
            .into_iter()
            .filter(|child| child.kind() == "decorator")
            .filter_map(|child| named_children(child).first().copied())
            .map(|child| parsed.node_text(child).to_string())
            .collect();
        return method.is_some_and(|method| {
            method.kind() == METHOD_KIND
                && decorators
                    .iter()
                    .all(|decorator| METHOD_DECORATORS.contains(&decorator.as_str()))
                && py_free_method(parsed, method, &decorators)
        });
    }
    NEUTRAL_MEMBER_KINDS.contains(&member.kind()) || python_docstring(member)
}

fn py_is_stateless(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if node.child_by_field_name("type_parameters").is_some() {
        return false;
    }
    if let Some(bases) = node.child_by_field_name("superclasses")
        && !named_children(bases)
            .iter()
            .all(|base| parsed.node_text(*base) == "object")
    {
        return false;
    }
    let members = node.child_by_field_name("body").map_or_else(Vec::new, named_children);
    let names: Vec<String> = members
        .iter()
        .filter_map(|member| {
            let method = member.child_by_field_name("definition").unwrap_or(*member);
            (method.kind() == METHOD_KIND).then(|| {
                method
                    .child_by_field_name("name")
                    .map(|name| parsed.node_text(name).to_string())
                    .unwrap_or_default()
            })
        })
        .collect();
    let public = names.iter().filter(|name| !name.starts_with('_')).count();
    (public < names.len() || (public <= 1 && !names.is_empty()))
        && members.iter().all(|member| py_free_member(parsed, *member))
}

fn py_used_as_namespace(parsed: &ParsedFile, node: Node<'_>, name: &str) -> bool {
    let outside: Vec<_> = named_children(parsed.root())
        .into_iter()
        .filter(|child| *child != node && !parsed.node_text(*child).starts_with("__all__"))
        .flat_map(crate::syntax::parsing::subtree_nodes)
        .collect();
    if outside
        .iter()
        .any(|found| found.kind() == "string" && parsed.node_text(*found).contains(name))
    {
        return false;
    }
    outside
        .iter()
        .filter(|found| found.kind() == "identifier" && parsed.node_text(**found) == name)
        .all(|found| {
            found.parent().is_some_and(|parent| {
                parent.kind() == "attribute" && parent.child_by_field_name("object") == Some(*found)
            })
        })
}

fn python_stateless(parsed: &ParsedFile) -> Vec<Finding> {
    let mut extended = None;
    let mut findings = Vec::new();
    for node in named_children(parsed.root()) {
        if node.kind() != "class_definition" {
            continue;
        }
        let name = node
            .child_by_field_name("name")
            .map(|found| parsed.node_text(found))
            .unwrap_or("");
        if (parsed.is_test && TEST_CLASS_NAME.is_match(name)) || !py_is_stateless(parsed, node) {
            continue;
        }
        let extended = extended.get_or_insert_with(|| py_extended_bases(parsed));
        if !extended.contains(name) && py_used_as_namespace(parsed, node, name) {
            findings.push(Finding::code(
                parsed.path.clone(),
                line_of(node),
                CHECK_ID,
                Severity::Warning,
                MESSAGE.replace("{name}", name),
            ));
        }
    }
    findings
}

fn js_static_method(node: Node<'_>) -> bool {
    let name = node.child_by_field_name("name");
    node.kind() == "method_definition"
        && children(node).iter().any(|child| child.kind() == "static")
        && !children(node)
            .iter()
            .any(|child| matches!(child.kind(), "decorator" | "get" | "set"))
        && name.is_some_and(|name| matches!(name.kind(), "property_identifier" | "private_property_identifier"))
        && !body_children(node).is_empty()
        && !crate::syntax::parsing::subtree_nodes(node)
            .iter()
            .any(|child| matches!(child.kind(), "this" | "super"))
}

fn js_is_public(parsed: &ParsedFile, method: Node<'_>) -> bool {
    let name = method
        .child_by_field_name("name")
        .map(|found| parsed.node_text(found))
        .unwrap_or("");
    !name.starts_with(['_', '#'])
        && !named_children(method)
            .iter()
            .any(|child| matches!(parsed.node_text(*child), "private" | "protected"))
}

fn js_namespace_only(parsed: &ParsedFile, node: Node<'_>, name: &str) -> bool {
    if parsed
        .nodes_of(&["string"])
        .iter()
        .any(|found| parsed.node_text(*found).contains(name))
    {
        return false;
    }
    let declaration = node.child_by_field_name("name");
    parsed
        .nodes_of(&["identifier", "type_identifier"])
        .iter()
        .filter(|found| Some(**found) != declaration && parsed.node_text(**found) == name)
        .all(|found| {
            found.parent().is_some_and(|parent| {
                parent.kind() == "member_expression"
                    && parent.child_by_field_name("object") == Some(*found)
                    && parent
                        .parent()
                        .is_none_or(|grandparent| !SCRIPT_WRITE_KINDS.contains(&grandparent.kind()))
            })
        })
}

fn script_stateless(parsed: &ParsedFile) -> Vec<Finding> {
    let classes = module_classes(parsed, &["class_declaration", "abstract_class_declaration"]);
    let mut candidates: Vec<_> = classes
        .iter()
        .filter(|(_, node)| {
            let methods = body_children(**node);
            plain_header(**node)
                && !methods.is_empty()
                && methods.iter().all(|method| js_static_method(*method))
                && methods.iter().filter(|method| js_is_public(parsed, **method)).count() == 1
        })
        .map(|(name, node)| (name.clone(), *node))
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    candidates.sort_by_key(|(_, node)| node.start_byte());
    let extended: HashSet<String> = parsed
        .nodes_of(ALL_SCRIPT_CLASSES)
        .into_iter()
        .filter_map(|node| base_name(parsed, node))
        .collect();
    candidates
        .into_iter()
        .filter(|(name, node)| !extended.contains(name) && js_namespace_only(parsed, *node, name))
        .map(|(name, node)| {
            Finding::code(
                parsed.path.clone(),
                line_of(node),
                CHECK_ID,
                Severity::Warning,
                MESSAGE.replace("{name}", &name),
            )
        })
        .collect()
}

pub fn check_stateless_classes(parsed: &ParsedFile) -> Vec<Finding> {
    match parsed.language {
        Language::Python
            if parsed.text.contains("class ")
                && (parsed.text.contains("staticmethod") || parsed.text.contains("classmethod")) =>
        {
            python_stateless(parsed)
        }
        language
            if language.is_script()
                && !parsed.is_test
                && parsed.text.contains("class ")
                && parsed.text.contains("static") =>
        {
            script_stateless(parsed)
        }
        _ => Vec::new(),
    }
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Stateless Classes",
    summary: "Python module-level classes that only group static or class methods, with one public method or private helpers, no bases, decorators, attributes, or instances. JS/TS: plain classes with one public static operation and optional private helpers, no state, this/super use, inheritance, decorators, or non-namespace references in their module.",
    languages: CheckLanguages::All,
    run: check_stateless_classes,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn findings(path: &str, source: &str, language: Language) -> Vec<Finding> {
        let parsed = ParsedFile::parse(
            path.to_string(),
            language,
            source.to_string(),
            path.starts_with("tests/") || path.starts_with("test_"),
        )
        .expect("parse fixture");
        check_stateless_classes(&parsed)
    }

    #[test]
    fn reports_python_namespace_class() {
        let source = "class PriceMath:\n    \"\"\"Price helpers.\"\"\"\n\n    @staticmethod\n    def line_total(unit_price, quantity):\n        return unit_price * quantity\n\n    @classmethod\n    def _discounted(cls, total, rate):\n        return total * (1 - rate)\n\n\nTOTAL = PriceMath.line_total(3, 4)\n";
        let found = findings("names.py", source, Language::Python);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].line, 1);
        assert_eq!(
            found[0].message,
            "class 'PriceMath' only groups functions that need no instance; make them module-level functions"
        );
    }

    #[test]
    fn keeps_python_classes_with_state_or_instances() {
        for source in [
            "class Names(Formatter):\n    @staticmethod\n    def full(given):\n        return given\n",
            "class Names:\n    SEPARATOR = ' '\n\n    @staticmethod\n    def full(given):\n        return given\n",
            "class Names:\n    @staticmethod\n    def full(given):\n        ...\n",
            "class Names:\n    @staticmethod\n    def full(given):\n        return given\n\nNAMES = Names()\n",
            "class Goal:\n    @staticmethod\n    def gte(value):\n        return value\n\n    @staticmethod\n    def lte(value):\n        return value\n",
        ] {
            assert!(findings("names.py", source, Language::Python).is_empty(), "{source}");
        }
    }

    #[test]
    fn reports_script_static_namespace_with_private_helper() {
        let source = "export class Totals { private static helper() { return 1; } static calculate(order) { return order.total; } }\n";
        let found = findings("totals.ts", source, Language::TypeScript);
        assert_eq!(found.iter().map(|finding| finding.line).collect::<Vec<_>>(), [1]);
        let instantiated = format!("{source}new Totals();\n");
        assert!(findings("totals.ts", &instantiated, Language::TypeScript).is_empty());
    }

    #[test]
    fn pytest_classes_are_exempt_only_in_tests() {
        let source = "class TestNames:\n    @staticmethod\n    def test_full():\n        assert full('a') == 'a'\n";
        assert!(findings("test_names.py", source, Language::Python).is_empty());
        assert_eq!(findings("names.py", source, Language::Python).len(), 1);
    }
}
