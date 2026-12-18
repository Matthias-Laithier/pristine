use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of, named_children};
use rules::{is_rust_app_setting, is_settings_file};
use shared::{ancestors, has_env_marker, sorted_lines};
use tree_sitter::Node;

pub const CHECK_ID: &str = rules::CHECK_ID;
pub const SCATTERED_SETTINGS: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Scattered Settings Reads",
    summary: "Flags application environment reads outside config/settings modules: Python os.environ/os.getenv and \
              proven env aliases; JS/TS process.env, destructuring, and forwarding; Rust std::env::var/var_os/vars/\
              vars_os and env::var/var_os. Tests, config/settings modules (and Rust services modules), Cargo build \
              scripts, benches/, examples/, subprocess/settings forwarding, and OS process variables are exempt.",
    languages: CheckLanguages::All,
    run: check_scattered_settings,
};
const EXEMPT_MODULES: &[&str] = &["config", "settings", "services"];
pub mod branches;
pub mod python;
pub mod rules;
pub mod script;
mod shared;
pub use shared::{NodeBatch, NodeCache};
fn mentions_environment(parsed: &ParsedFile) -> bool {
    let text = &parsed.text;
    match parsed.language {
        Language::Python => text.contains("env") || text.contains("_Environ"),
        Language::Rust => has_env_marker(text),
        language if language.is_script() => {
            has_env_marker(text)
                || ["process", "ProcessEnv", "dotenv"]
                    .iter()
                    .any(|marker| text.contains(marker))
        }
        _ => true,
    }
}
fn is_exempt_path(parsed: &ParsedFile) -> bool {
    match parsed.language {
        Language::Python => rules::is_settings_file(parsed, false),
        Language::Rust => is_exempt_file(parsed),
        language if language.is_script() => rules::is_settings_file(parsed, true),
        _ => false,
    }
}
fn check_scattered_settings(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test || is_exempt_path(parsed) || !mentions_environment(parsed) {
        return Vec::new();
    }
    let lines = match parsed.language {
        Language::Python => python::python_read_lines(parsed),
        Language::Rust => rust_read_lines(parsed),
        language if language.is_script() => script::script_read_lines(parsed),
        _ => Vec::new(),
    };
    lines
        .into_iter()
        .map(|line| Finding::code(parsed.path.clone(), line, CHECK_ID, Severity::Warning, rules::MESSAGE))
        .collect()
}
#[cfg(test)]
mod rust_path_tests;
#[cfg(test)]
#[path = "../tests/scattered_settings/mod.rs"]
mod tests;

pub fn is_exempt_file(parsed: &ParsedFile) -> bool {
    if parsed.is_test || is_settings_file(parsed, false) {
        return true;
    }
    let path = parsed.pure_path();
    path.components().any(|part| {
        matches!(
            part.as_os_str().to_str(),
            Some("tests" | "services" | "benches" | "examples")
        )
    }) || path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == "build.rs")
        || path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .is_some_and(|stem| stem == "services")
}
fn is_test_attribute(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let compact: String = parsed
        .node_text(node)
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    compact.contains("#[cfg(test)]") || compact.contains("#[test]")
}
fn has_test_attributes(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if node
        .child_by_field_name("attributes")
        .is_some_and(|attributes| is_test_attribute(parsed, attributes))
        || (node.kind() != "source_file"
            && named_children(node)
                .into_iter()
                .any(|child| child.kind() == "attribute_item" && is_test_attribute(parsed, child)))
    {
        return true;
    }
    let mut current = node.prev_named_sibling();
    while let Some(sibling) = current {
        if sibling.kind() != "attribute_item" {
            break;
        }
        if is_test_attribute(parsed, sibling) {
            return true;
        }
        current = sibling.prev_named_sibling();
    }
    false
}
fn in_exempt_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    ancestors(node).into_iter().any(|ancestor| {
        has_test_attributes(parsed, ancestor)
            || (ancestor.kind() == "mod_item"
                && parsed
                    .text_of(ancestor.child_by_field_name("name"))
                    .is_some_and(|name| EXEMPT_MODULES.contains(&name)))
    })
}
enum EnvRead {
    Keyed,
    All,
}
fn env_read(parsed: &ParsedFile, call: Node<'_>) -> Option<EnvRead> {
    let function = call
        .child_by_field_name("function")
        .filter(|function| function.kind() == "scoped_identifier")?;
    let callee: String = parsed.node_text(function).split_whitespace().collect();
    match callee.trim_start_matches("::") {
        "std::env::var" | "std::env::var_os" | "env::var" | "env::var_os" => Some(EnvRead::Keyed),
        "std::env::vars" | "std::env::vars_os" => Some(EnvRead::All),
        _ => None,
    }
}
fn string_key<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
    let arguments = call.child_by_field_name("arguments")?;
    let first = named_children(arguments).into_iter().next()?;
    if !matches!(first.kind(), "string_literal" | "raw_string_literal") {
        return None;
    }
    let children = named_children(first);
    let [content] = children.as_slice() else {
        return None;
    };
    (content.kind() == "string_content").then(|| parsed.node_text(*content))
}
pub fn rust_read_lines(parsed: &ParsedFile) -> Vec<usize> {
    if is_exempt_file(parsed) {
        return Vec::new();
    }
    let nodes = NodeCache::new(parsed);
    let lines = nodes.nodes(&["call_expression"]).filter_map(|call| {
        if in_exempt_scope(parsed, call) {
            return None;
        }
        let is_app_read = match env_read(parsed, call)? {
            EnvRead::All => true,
            EnvRead::Keyed => string_key(parsed, call).is_some_and(is_rust_app_setting),
        };
        is_app_read.then(|| line_of(call))
    });
    sorted_lines(lines)
}
