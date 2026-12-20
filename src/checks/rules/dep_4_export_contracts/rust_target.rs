use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::compact_str;
use crate::syntax::{ParsedFile, line_of};

const EXPORTS_ID: &str = "DEP-4";

fn enclosing_declared_mods<'a>(parsed: &'a ParsedFile, scope: Node<'_>) -> FxHashSet<&'a str> {
    let mut cursor = scope.walk();
    scope
        .named_children(&mut cursor)
        .filter(|child| child.kind() == "mod_item")
        .filter_map(|child| parsed.text_of(child.child_by_field_name("name")))
        .collect()
}

fn scoped_list_path(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    (node.kind() == "scoped_use_list")
        .then(|| node.child_by_field_name("path"))
        .flatten()
        .map(|path| compact_str(parsed.node_text(path)).into_owned())
        .filter(|compact| !compact.is_empty())
}

fn wildcard_target(parsed: &ParsedFile, wildcard: Node<'_>, use_decl: Node<'_>) -> String {
    let mut segments: Vec<String> = std::iter::successors(wildcard.parent(), |node| node.parent())
        .take_while(|node| node.id() != use_decl.id())
        .filter_map(|node| scoped_list_path(parsed, node))
        .collect();
    segments.reverse();
    let leaf = compact_str(parsed.node_text(wildcard));
    if !leaf.is_empty() {
        segments.push(leaf.into_owned());
    }
    segments.join("::")
}

fn is_prelude_target(target: &str) -> bool {
    let trimmed = target.strip_prefix("::").unwrap_or(target);
    trimmed == "prelude::*" || trimmed.ends_with("::prelude::*")
}

fn is_local_target<'a>(
    parsed: &'a ParsedFile,
    scope: Node<'_>,
    target: &str,
    declared_mods: &mut Option<FxHashSet<&'a str>>,
) -> bool {
    if target.starts_with("::") {
        return false;
    }
    let Some(root) = target.split("::").next() else {
        return false;
    };
    if matches!(root, "crate" | "self" | "super") {
        return true;
    }
    declared_mods
        .get_or_insert_with(|| enclosing_declared_mods(parsed, scope))
        .contains(root)
}

pub(super) fn emit_wildcard<'a>(
    parsed: &'a ParsedFile,
    scope: Node<'_>,
    use_decl: Node<'_>,
    wildcard: Node<'_>,
    declared_mods: &mut Option<FxHashSet<&'a str>>,
    findings: &mut Vec<Finding>,
) {
    let target = wildcard_target(parsed, wildcard, use_decl);
    if is_prelude_target(&target) || !is_local_target(parsed, scope, &target, declared_mods) {
        return;
    }
    findings.push(Finding::code(
        parsed.path.clone(),
        line_of(wildcard),
        EXPORTS_ID,
        Severity::Warning,
        format!("public wildcard re-export of '{target}'; re-export the public names explicitly"),
    ));
}
