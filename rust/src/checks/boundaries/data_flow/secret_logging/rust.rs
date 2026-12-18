use tree_sitter::Node;

use super::names::{SAFE_METADATA_ATTRS, SAFE_WRAPPERS, has_safe_prefix, is_secret_identifier};
use super::{CHECK_ID, LOG_FIX};
use crate::checks::boundaries::data_flow::common::{extend_findings, finding_at, in_rust_test_scope};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, named_children};

const TEST_ATTRIBUTES: &[&str] = &[
    "#[cfg(test)]",
    "#![cfg(test)]",
    "#[test]",
    "#[tokio::test]",
    "#[async_std::test]",
    "#[rstest]",
];
const CREDENTIAL_WORDS: &[(&str, &str)] = &[
    ("credential", "Credential"),
    ("credentials", "Credentials"),
    ("bearer", "Bearer"),
];

fn is_test_attribute(text: &str) -> bool {
    let compact: String = text.chars().filter(|character| !character.is_whitespace()).collect();
    if TEST_ATTRIBUTES.contains(&compact.as_str()) {
        return true;
    }
    compact.starts_with("#[cfg(all(test") || compact.starts_with("#![cfg(all(test")
}

fn identifier_name(text: &str) -> &str {
    text.strip_prefix("r#").unwrap_or(text)
}

fn rust_secret_name(name: &str) -> bool {
    if has_safe_prefix(name) {
        return false;
    }
    if is_secret_identifier(name) {
        return true;
    }
    let lowered = name.to_lowercase();
    CREDENTIAL_WORDS
        .iter()
        .any(|(snake, camel)| lowered == *snake || lowered.ends_with(&format!("_{snake}")) || name.ends_with(camel))
}

fn safe_rust_call(name: &str) -> bool {
    has_safe_prefix(name) || SAFE_WRAPPERS.contains(&name)
}

fn safe_call_token(parsed: &ParsedFile, children: &[Node<'_>], index: usize) -> bool {
    let Some(previous) = index.checked_sub(1).and_then(|previous| children.get(previous)) else {
        return false;
    };
    children[index].kind() == "token_tree"
        && previous.kind() == "identifier"
        && safe_rust_call(identifier_name(parsed.node_text(*previous)))
}

fn safe_method_token(parsed: &ParsedFile, children: &[Node<'_>], index: usize) -> bool {
    let Some(next) = children.get(index + 1).copied() else {
        return false;
    };
    if next.kind() != "identifier" {
        return false;
    }
    let next_name = identifier_name(parsed.node_text(next));
    SAFE_METADATA_ATTRS.contains(&next_name)
        || (SAFE_WRAPPERS.contains(&next_name)
            && children
                .get(index + 2)
                .is_some_and(|after| after.kind() == "token_tree"))
}

fn secret_identifier(parsed: &ParsedFile, children: &[Node<'_>], index: usize) -> Option<String> {
    let child = children[index];
    if child.kind() != "identifier" {
        return None;
    }
    let name = identifier_name(parsed.node_text(child));
    if safe_method_token(parsed, children, index) || !rust_secret_name(name) {
        return None;
    }
    Some(name.to_string())
}

fn rust_secret_token(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    let children = named_children(node);
    for (index, child) in children.iter().enumerate() {
        if safe_call_token(parsed, &children, index) {
            continue;
        }
        if let Some(name) = secret_identifier(parsed, &children, index) {
            return Some(name);
        }
        if let Some(found) = rust_secret_token(parsed, *child) {
            return Some(found);
        }
    }
    None
}

fn env_dump(text: &str) -> bool {
    let compact: String = text.chars().filter(|character| !character.is_whitespace()).collect();
    compact.match_indices("std::env::vars()").any(|(index, _)| {
        index == 0 || (!compact.as_bytes()[index - 1].is_ascii_alphanumeric() && compact.as_bytes()[index - 1] != b'_')
    })
}

fn is_log_macro(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let Some(name) = node.child_by_field_name("macro") else {
        return false;
    };
    let name: String = parsed.node_text(name).split_whitespace().collect();
    let mut parts = name.trim_start_matches("::").split("::");
    matches!(parts.next(), Some("log") | Some("tracing"))
        && matches!(parts.next(), Some("info" | "warn" | "error" | "debug" | "trace"))
        && parts.next().is_none()
}

pub(super) fn sensitive_logging(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    extend_findings(parsed.nodes_of(&["macro_invocation"]), &mut findings, |node| {
        if in_rust_test_scope(parsed, node, is_test_attribute) || !is_log_macro(parsed, node) {
            return None;
        }
        let tokens = named_children(node)
            .into_iter()
            .find(|child| child.kind() == "token_tree")?;
        let leaked = if env_dump(parsed.node_text(tokens)) {
            Some("std::env::vars()".to_string())
        } else {
            rust_secret_token(parsed, tokens)
        };
        leaked.map(|leaked| {
            finding_at(
                parsed,
                node,
                CHECK_ID,
                Severity::Error,
                format!("logs sensitive value '{leaked}'; {LOG_FIX}"),
            )
        })
    });
    findings
}
