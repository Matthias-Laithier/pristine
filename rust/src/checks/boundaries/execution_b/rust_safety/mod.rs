mod locks;
mod rules;

use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of, named_children};

use rules::{RULE_KINDS, message};

const TEST_ATTRIBUTES: &[&str] = &["test", "tokio::test", "async_std::test", "rstest", "proptest"];
const TEST_SCOPE_KINDS: &[&str] = &["mod_item", "function_item", "impl_item", "struct_item", "trait_item"];
const ATTRIBUTE_KINDS: &[&str] = &["attributes", "attribute_item", "inner_attribute_item"];
const NON_PRODUCTION_TARGET_DIRS: &[&str] = &["benches", "examples", "test_helpers"];
const NON_PRODUCTION_TARGET_FILES: &[&str] =
    &["build.rs", "testutil.rs", "test_util.rs", "test_utils.rs", "testing.rs"];

pub const CHECK: FileCheck = FileCheck {
    check_id: "SAFE-42",
    title: "Rust Safety, Panic, and Footgun Hygiene",
    summary: concat!(
        "Rust safety and footgun hygiene in production code: unsafe blocks/functions/impls/traits and ",
        "#[allow(unsafe_code)], .unwrap()/.expect(), panic!/dbg!, transmute/mem::forget/mem::zeroed/mem::uninitialized/",
        "Box::leak and *_unchecked calls, static mut, std::process::exit/abort from library code, and sync lock guards ",
        "held across .await (all error). Test files, #[cfg(test)]/#[test]/#[tokio::test] scopes, Cargo benches/, ",
        "examples/, build.rs and test-utility paths are exempt; main.rs or bin/ paths are exempt only for process exits."
    ),
    languages: CheckLanguages::RustOnly,
    run: check_rust_safety,
};

pub fn check_rust_safety(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.language.is_rust() || parsed.is_test || is_non_production_cargo_target(parsed) {
        return Vec::new();
    }
    let mut findings: Vec<Finding> = parsed
        .nodes_of(RULE_KINDS)
        .into_iter()
        .filter(|node| !is_in_rust_test_scope(parsed, *node))
        .filter_map(|node| {
            let message = message(parsed, node)?;
            Some(Finding::code(
                parsed.path.clone(),
                line_of(node),
                "SAFE-42",
                Severity::Error,
                message,
            ))
        })
        .collect();
    if findings.len() > 1 {
        findings.sort_by(compare_findings);
    }
    findings
}

fn compare_findings(left: &Finding, right: &Finding) -> std::cmp::Ordering {
    left.line
        .cmp(&right.line)
        .then_with(|| left.message.cmp(&right.message))
}

fn is_non_production_cargo_target(parsed: &ParsedFile) -> bool {
    let path = parsed.pure_path();
    let file_name = path.file_name().and_then(|name| name.to_str());
    file_name.is_some_and(|name| NON_PRODUCTION_TARGET_FILES.contains(&name))
        || path
            .components()
            .filter_map(|component| component.as_os_str().to_str())
            .any(|name| NON_PRODUCTION_TARGET_DIRS.contains(&name))
}

pub fn is_in_rust_test_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if parsed.is_test {
        return true;
    }
    let mut current = Some(node);
    while let Some(item) = current {
        if TEST_SCOPE_KINDS.contains(&item.kind()) && has_test_attribute(parsed, item) {
            return true;
        }
        current = item.parent();
    }
    false
}

fn has_test_attribute(parsed: &ParsedFile, item: Node<'_>) -> bool {
    let mut candidates = named_children(item);
    let mut sibling = item.prev_sibling();
    while let Some(current) = sibling.filter(|node| ATTRIBUTE_KINDS.contains(&node.kind())) {
        candidates.push(current);
        sibling = current.prev_sibling();
    }
    candidates
        .into_iter()
        .filter(|node| ATTRIBUTE_KINDS.contains(&node.kind()))
        .flat_map(|node| {
            if node.kind() == "attributes" {
                named_children(node)
            } else {
                vec![node]
            }
        })
        .any(|attribute| {
            let text = parsed.node_text(attribute);
            text.contains("test") && is_test_attribute(text)
        })
}

fn is_test_attribute(text: &str) -> bool {
    let compact: String = text.chars().filter(|character| !character.is_whitespace()).collect();
    let Some(inner) = compact.strip_prefix("#![").or_else(|| compact.strip_prefix("#[")) else {
        return false;
    };
    let Some(inner) = inner.strip_suffix(']') else {
        return false;
    };
    let Some(cfg) = inner.strip_prefix("cfg(").and_then(|rest| rest.strip_suffix(')')) else {
        return TEST_ATTRIBUTES
            .iter()
            .any(|name| inner == *name || inner.strip_prefix(name).is_some_and(|rest| rest.starts_with('(')));
    };
    cfg == "test"
        || cfg == "all(test)"
        || cfg.starts_with("all(test,")
        || cfg == "any(test)"
        || cfg.starts_with("any(test,")
}

#[cfg(test)]
mod tests;
