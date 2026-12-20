use tree_sitter::Node;

use super::names::{env_key_secret, identifier_secret, member_secret};
use super::{SCRIPT_LOG_METHODS, SCRIPT_LOG_RECEIVERS, SECRET_HINT};
use crate::syntax::ParsedFile;

pub(super) fn args_hint(text: &str) -> bool {
    text.contains("process.env") || SECRET_HINT.as_ref().is_some_and(|hint| hint.is_match(text))
}

pub(super) fn node_secret(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if node.kind() == "subscript_expression"
        && parsed.text_of(node.child_by_field_name("object")) == Some("process.env")
    {
        return env_key_secret(parsed, node, node.child_by_field_name("index"));
    }
    match node.kind() {
        "member_expression" => member_secret(
            parsed,
            node,
            "process.env",
            "member_expression",
            "subscript_expression",
            "property",
        ),
        "shorthand_property_identifier" | "identifier" => {
            identifier_secret(parsed, node, "member_expression", "property")
        }
        _ => None,
    }
}

pub(super) fn is_log_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(function) = call
        .child_by_field_name("function")
        .filter(|fun| fun.kind() == "member_expression")
    else {
        return false;
    };
    let raw = parsed.text_of(Some(function)).unwrap_or("");
    if !raw.contains("console") && !raw.contains("log") {
        return false;
    }
    let method = parsed.text_of(function.child_by_field_name("property")).unwrap_or("");
    if !SCRIPT_LOG_METHODS.contains(&method) {
        return false;
    }
    let receiver = parsed.text_of(function.child_by_field_name("object")).unwrap_or("");
    SCRIPT_LOG_RECEIVERS.contains(&receiver.rsplit('.').next().unwrap_or("").trim())
}
