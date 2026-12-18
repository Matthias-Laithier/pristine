use tree_sitter::Node;

use super::names::{env_key_secret, fast_callee, identifier_secret, member_secret};
use super::{PY_LOG_METHODS, PY_LOG_RECEIVERS, SECRET_HINT};
use crate::syntax::{ParsedFile, named_children};

pub(super) fn args_hint(text: &str) -> bool {
    text.contains("environ") || text.contains("getenv") || SECRET_HINT.as_ref().is_some_and(|hint| hint.is_match(text))
}

fn env_get_secret(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    let callee = fast_callee(parsed, node);
    if callee != "os.environ.get" && callee != "os.getenv" {
        return None;
    }
    let arguments = node.child_by_field_name("arguments")?;
    let first = named_children(arguments).into_iter().next();
    env_key_secret(parsed, node, first)
}

pub(super) fn node_secret(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if node.kind() == "subscript" {
        let is_environ = parsed.text_of(node.child_by_field_name("value")) == Some("os.environ");
        if is_environ {
            return env_key_secret(parsed, node, node.child_by_field_name("subscript"));
        }
    }
    match node.kind() {
        "call" => env_get_secret(parsed, node),
        "attribute" => member_secret(parsed, node, "os.environ", "attribute", "subscript", "attribute"),
        "identifier" => identifier_secret(parsed, node, "attribute", "attribute"),
        _ => None,
    }
}

pub(super) fn is_log_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    if function.kind() == "identifier" {
        return parsed.text_of(Some(function)) == Some("print");
    }
    if function.kind() != "attribute" || !parsed.text_of(Some(function)).unwrap_or("").contains("log") {
        return false;
    }
    let method = parsed.text_of(function.child_by_field_name("attribute")).unwrap_or("");
    let receiver = parsed.text_of(function.child_by_field_name("object")).unwrap_or("");
    PY_LOG_METHODS.contains(&method) && PY_LOG_RECEIVERS.contains(&receiver.rsplit('.').next().unwrap_or("").trim())
}
