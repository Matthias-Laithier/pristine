#[cfg(test)]
mod tests;

use tree_sitter::Node;

use crate::checks::core::readability_python::contract::finding;
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, is_in_rust_test_scope};

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: "STR-28",
        anchor: FindingScope::Line,
        title: "Redundant Import Aliases",
        summary: concat!(
            "Redundant self-aliases in Python imports (import x as x, from m import x as x) and Rust use declarations ",
            "(use foo::Bar as Bar, use foo::{self as foo}). Tests and .pyi stubs are exempt; Rust trait `as _` and ",
            "renaming aliases remain allowed."
        ),
        languages: CheckLanguages::PythonAndRust,
        run: check_redundant_import_aliases,
    },
    visitor: NodeVisitor::Stateless {
        kinds: visitor_kinds,
        prefilter: visitor_prefilter,
        visit: visit_node,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/aliases.rs",
    "use crate::orders::Order as Order;\n",
));

const PYTHON_ALIAS_KINDS: &[&str] = &["aliased_import"];
const RUST_ALIAS_KINDS: &[&str] = &["use_as_clause"];

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Python => PYTHON_ALIAS_KINDS,
        Language::Rust => RUST_ALIAS_KINDS,
        _ => &[],
    }
}

fn visitor_prefilter(parsed: &ParsedFile) -> bool {
    match parsed.language {
        Language::Python => alias_applies(parsed),
        Language::Rust => !parsed.is_test && parsed.text.contains("as"),
        _ => false,
    }
}

fn visit_node(parsed: &ParsedFile, node: Node<'_>, out: &mut Vec<Finding>) {
    if parsed.language.is_rust() {
        if !is_in_rust_test_scope(parsed, node)
            && let Some((source_label, alias_raw)) = redundant_rust_alias(parsed, node)
        {
            let message =
                format!("Redundant Rust use alias '{source_label} as {alias_raw}' is banned; drop the redundant alias");
            out.push(finding(parsed, node, "STR-28", Severity::Error, message));
        }
    } else if redundant_alias(parsed, node) {
        out.push(finding(
            parsed,
            node,
            "STR-28",
            Severity::Error,
            alias_message(parsed, node),
        ));
    }
}

fn alias_applies(parsed: &ParsedFile) -> bool {
    parsed.language == Language::Python
        && !parsed.is_test
        && !parsed.path.ends_with(".pyi")
        && parsed.text.contains("as")
}

fn redundant_alias(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let (Some(name), Some(alias)) = (node.child_by_field_name("name"), node.child_by_field_name("alias")) else {
        return false;
    };
    parsed.node_text(name) == parsed.node_text(alias)
}

fn alias_message(parsed: &ParsedFile, node: Node<'_>) -> String {
    let name = node
        .child_by_field_name("name")
        .map_or("", |name| parsed.node_text(name));
    format!(
        "Redundant Python import alias '{name} as {name}' is banned; drop the redundant alias and import directly from the owning module"
    )
}

fn last_path_segment<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<(&'a str, bool)> {
    if node.kind() != "scoped_identifier" {
        let text = parsed.node_text(node);
        return (!text.is_empty()).then_some((text, text == "self"));
    }
    let name = node.child_by_field_name("name")?;
    let name_text = parsed.node_text(name);
    if name_text != "self" {
        return Some((name_text, false));
    }
    node.child_by_field_name("path")
        .and_then(|parent| last_path_segment(parsed, parent))
        .map(|(segment, _)| (segment, true))
}

fn enclosing_use_list_segment<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    std::iter::successors(node.parent(), |current| current.parent())
        .find(|current| current.kind() == "scoped_use_list")
        .and_then(|list| list.child_by_field_name("path"))
        .and_then(|path| last_path_segment(parsed, path))
        .map(|(segment, _)| segment)
}

fn redundant_rust_alias<'a>(parsed: &'a ParsedFile, clause: Node<'_>) -> Option<(&'a str, &'a str)> {
    let path = clause.child_by_field_name("path")?;
    let alias = clause.child_by_field_name("alias")?;
    let alias_raw = parsed.node_text(alias);
    if alias_raw == "_" {
        return None;
    }
    let (target_raw, via_self) = if parsed.node_text(path) == "self" {
        (enclosing_use_list_segment(parsed, clause)?, true)
    } else {
        last_path_segment(parsed, path)?
    };
    let target = target_raw.trim_start_matches("r#");
    let alias_name = alias_raw.trim_start_matches("r#");
    let source_label = if via_self { "self" } else { alias_raw };
    (!target.is_empty() && target == alias_name).then_some((source_label, alias_raw))
}

fn check_redundant_import_aliases(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
