use tree_sitter::Node;

use crate::checks::boundaries::execution_a::common;
use crate::clients::literals::string_content;
use crate::syntax::parsing::JSX_KINDS;
use crate::syntax::{ParsedFile, named_children};

const BROWSER_FRAMEWORKS: &[&str] = &[
    "react",
    "react-dom",
    "preact",
    "vue",
    "svelte",
    "solid-js",
    "@angular/core",
];

fn is_browser_module(module: &str) -> bool {
    BROWSER_FRAMEWORKS.iter().any(|framework| {
        module
            .strip_prefix(framework)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

fn is_require_browser(parsed: &ParsedFile, call: Node<'_>) -> bool {
    if common::text(parsed, call.child_by_field_name("function")) != "require" {
        return false;
    }
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return false;
    };
    named_children(arguments)
        .first()
        .and_then(|argument| string_content(parsed, Some(*argument)))
        .is_some_and(|module| is_browser_module(&module))
}

pub(super) fn is_browser_code(parsed: &ParsedFile) -> bool {
    let first = named_children(parsed.root())
        .into_iter()
        .find(|child| child.kind() != "comment");
    let directive = first
        .filter(|child| child.kind() == "expression_statement" && child.named_child_count() > 0)
        .and_then(|child| named_children(child).into_iter().next());
    if string_content(parsed, directive).as_deref() == Some("use client")
        || JSX_KINDS.iter().any(|kind| parsed.has_kind(kind))
    {
        return true;
    }
    let has_import = parsed
        .nodes_of(&["import_statement"])
        .into_iter()
        .filter_map(|node| string_content(parsed, node.child_by_field_name("source")))
        .any(|module| is_browser_module(&module));
    has_import
        || (parsed.text.contains("require")
            && parsed
                .nodes_of(&["call_expression"])
                .into_iter()
                .any(|call| is_require_browser(parsed, call)))
}
