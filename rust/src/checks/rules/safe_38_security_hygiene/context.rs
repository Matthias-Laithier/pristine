use super::secret_names::{is_comparison_secret_name, is_random_secret_context, is_rotation_compare_name};
use crate::clients::literals::string_content;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{FUNCTION_KINDS, ParsedFile};
use tree_sitter::Node;

const BROWSER_CLIENT_PATHS: &[&str] = &[
    "/apps/web/",
    "/frontend/",
    "/client/",
    "/components/",
    "/hooks/",
    "/pages/",
];
const SERVER_IMPORT_SPECIFIERS: &[&str] = &["node:crypto", "crypto", "express", "fastify", "hono", "next/server"];
pub(super) fn leaf_name<'a>(parsed: &'a ParsedFile, node: Node<'_>, member_kind: &str, field_name: &str) -> &'a str {
    if node.kind() == "identifier" {
        return parsed.node_text(node);
    }
    if node.kind() == member_kind {
        return parsed.text_of(node.child_by_field_name(field_name)).unwrap_or("");
    }
    ""
}

pub(super) fn secret_operand_name<'a>(
    parsed: &'a ParsedFile,
    node: Node<'_>,
    member_kind: &str,
    field_name: &str,
) -> Option<&'a str> {
    let leaf = leaf_name(parsed, node, member_kind, field_name);
    if leaf.is_empty() || !is_comparison_secret_name(leaf) {
        return None;
    }
    if node.kind() == member_kind {
        Some(parsed.node_text(node))
    } else {
        Some(leaf)
    }
}

pub(super) fn comparison_secret(
    parsed: &ParsedFile,
    left: Node<'_>,
    right: Node<'_>,
    member_kind: &str,
    field_name: &str,
) -> Option<String> {
    if is_rotation_compare_name(leaf_name(parsed, left, member_kind, field_name))
        || is_rotation_compare_name(leaf_name(parsed, right, member_kind, field_name))
    {
        return None;
    }
    secret_operand_name(parsed, left, member_kind, field_name)
        .or_else(|| secret_operand_name(parsed, right, member_kind, field_name))
        .map(str::to_string)
}

fn named_random_context(name: &str) -> Option<String> {
    is_random_secret_context(name).then(|| name.to_string())
}

pub(super) fn python_random_context(parsed: &ParsedFile, call: Node<'_>) -> Option<String> {
    for ancestor in ancestors(call) {
        if ancestor.kind() == "function_definition" {
            return named_random_context(parsed.function_name(ancestor));
        }
        if ancestor.kind() == "assignment"
            && let Some(target) = assignment_target(parsed, ancestor, "left")
        {
            return Some(target);
        }
    }
    None
}

fn script_context_name<'a>(parsed: &'a ParsedFile, function: Node<'_>) -> &'a str {
    parsed
        .script_function_name(function)
        .unwrap_or_else(|| parsed.function_name(function))
}

fn assignment_target(parsed: &ParsedFile, current: Node<'_>, field: &str) -> Option<String> {
    let target = parsed.text_of(current.child_by_field_name(field)).unwrap_or("");
    let target = target.rsplit('.').next().unwrap_or("");
    (!target.is_empty() && is_random_secret_context(target)).then(|| target.to_string())
}

pub(super) fn context_field(current: Node<'_>) -> Option<&'static str> {
    match current.kind() {
        "variable_declarator" => Some("name"),
        "let_declaration" => Some("pattern"),
        "assignment_expression" => Some("left"),
        "function_item" => Some("name"),
        _ => None,
    }
}

pub(super) fn script_random_context(parsed: &ParsedFile, call: Node<'_>) -> Option<String> {
    for ancestor in ancestors(call) {
        if FUNCTION_KINDS.contains(&ancestor.kind()) {
            return named_random_context(script_context_name(parsed, ancestor));
        }
        if let Some(field) = context_field(ancestor)
            && let Some(target) = assignment_target(parsed, ancestor, field)
        {
            return Some(target);
        }
    }
    None
}

fn is_server_specifier(source: Option<String>) -> bool {
    source.is_some_and(|source| SERVER_IMPORT_SPECIFIERS.contains(&source.as_str()))
}

fn imports_server_module(parsed: &ParsedFile) -> bool {
    for statement in parsed.nodes_of(&["import_statement"]) {
        if is_server_specifier(string_content(parsed, statement.child_by_field_name("source"))) {
            return true;
        }
    }
    false
}

fn require_call_imports_server(parsed: &ParsedFile, call: Node<'_>) -> bool {
    if parsed.text_of(call.child_by_field_name("function")) != Some("require") {
        return false;
    }
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return false;
    };
    if arguments.named_child_count() == 0 {
        return false;
    }
    is_server_specifier(string_content(parsed, arguments.named_child(0)))
}

pub(super) fn imports_server_runtime(parsed: &ParsedFile) -> bool {
    if !SERVER_IMPORT_SPECIFIERS.iter().any(|spec| parsed.text.contains(spec)) {
        return false;
    }
    if imports_server_module(parsed) {
        return true;
    }
    if !parsed.text.contains("require") {
        return false;
    }
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .any(|call| require_call_imports_server(parsed, call))
}

pub(super) fn is_browser_client_file(parsed: &ParsedFile) -> bool {
    let normalized = format!("/{}", parsed.path.replace('\\', "/").trim_start_matches('/'));
    if normalized.ends_with(".tsx") || normalized.ends_with(".jsx") {
        return true;
    }
    if normalized.contains("/api/") || !BROWSER_CLIENT_PATHS.iter().any(|segment| normalized.contains(segment)) {
        return false;
    }
    !imports_server_runtime(parsed)
}
