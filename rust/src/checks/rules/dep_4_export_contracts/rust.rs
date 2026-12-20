use tree_sitter::{Node, TreeCursor};

use crate::imports::rust_imports::is_rust_test_support;
use crate::reports::findings::Finding;
use crate::syntax::parsing::compact_str;
use crate::syntax::{ParsedFile, is_in_rust_test_scope};

use super::rust_target::emit_wildcard;

fn is_prelude_file(path: &str) -> bool {
    let mut parts = path.rsplit(['/', '\\']);
    let Some(name) = parts.next() else {
        return false;
    };
    name == "prelude.rs" || (name == "mod.rs" && parts.next() == Some("prelude"))
}

fn may_have_pub_wildcard(text: &str) -> bool {
    memchr::memchr(b'*', text.as_bytes()).is_some() && text.contains("pub") && text.contains("use")
}

fn is_unrestricted_pub(parsed: &ParsedFile, use_decl: Node<'_>) -> bool {
    let mut cursor = use_decl.walk();
    use_decl
        .named_children(&mut cursor)
        .find(|child| child.kind() == "visibility_modifier")
        .is_some_and(|vis| compact_str(parsed.node_text(vis)) == "pub")
}

fn is_cfg_facade_attr(parsed: &ParsedFile, attr: Node<'_>) -> bool {
    let compact = compact_str(parsed.node_text(attr));
    compact.starts_with("#[cfg(") && compact != "#[cfg(not(test))]"
}

fn is_test_mod_name(parsed: &ParsedFile, node: Node<'_>) -> bool {
    parsed
        .text_of(node.child_by_field_name("name"))
        .is_some_and(|name| matches!(name, "test" | "tests"))
}

fn is_non_use_item(kind: &str) -> bool {
    matches!(
        kind,
        "struct_item"
            | "enum_item"
            | "union_item"
            | "type_item"
            | "macro_invocation"
            | "macro_definition"
            | "extern_crate_declaration"
            | "foreign_mod_item"
            | "string_literal"
            | "raw_string_literal"
    )
}

fn advance_within(cursor: &mut TreeCursor<'_>, root_id: usize) -> bool {
    loop {
        if cursor.node().id() == root_id {
            return false;
        }
        if cursor.goto_next_sibling() {
            return true;
        }
        if !cursor.goto_parent() {
            return false;
        }
    }
}

fn collect_use_wildcards(parsed: &ParsedFile, scope: Node<'_>, use_decl: Node<'_>, findings: &mut Vec<Finding>) {
    let mut cursor = use_decl.walk();
    let root_id = use_decl.id();
    let mut declared_mods = None;
    if !cursor.goto_first_child() {
        return;
    }
    loop {
        let node = cursor.node();
        if node.kind() == "use_wildcard" {
            emit_wildcard(parsed, scope, use_decl, node, &mut declared_mods, findings);
        } else if node.child_count() > 0 && cursor.goto_first_child() {
            continue;
        }
        if !advance_within(&mut cursor, root_id) {
            break;
        }
    }
}

fn inspect_use_decl(
    parsed: &ParsedFile,
    scope: Node<'_>,
    use_decl: Node<'_>,
    cfg_gated: bool,
    findings: &mut Vec<Finding>,
) {
    if cfg_gated
        || memchr::memchr(b'*', parsed.node_text(use_decl).as_bytes()).is_none()
        || !is_unrestricted_pub(parsed, use_decl)
        || is_in_rust_test_scope(parsed, use_decl)
    {
        return;
    }
    collect_use_wildcards(parsed, scope, use_decl, findings);
}

fn walk_scope(parsed: &ParsedFile, scope: Node<'_>, findings: &mut Vec<Finding>) {
    let mut cursor = scope.walk();
    let mut pending_cfg = false;
    for child in scope.named_children(&mut cursor) {
        let kind = child.kind();
        if kind == "attribute_item" {
            pending_cfg = pending_cfg || is_cfg_facade_attr(parsed, child);
            continue;
        }
        if matches!(
            kind,
            "inner_attribute_item" | "line_comment" | "block_comment" | "doc_comment"
        ) {
            continue;
        }
        let cfg_gated = std::mem::replace(&mut pending_cfg, false);
        visit_scope_item(parsed, scope, child, kind, cfg_gated, findings);
    }
}

fn visit_scope_item(
    parsed: &ParsedFile,
    scope: Node<'_>,
    child: Node<'_>,
    kind: &str,
    cfg_gated: bool,
    findings: &mut Vec<Finding>,
) {
    if kind == "use_declaration" {
        inspect_use_decl(parsed, scope, child, cfg_gated, findings);
    } else if kind == "mod_item" {
        if !is_test_mod_name(parsed, child)
            && !is_in_rust_test_scope(parsed, child)
            && may_have_pub_wildcard(parsed.node_text(child))
            && let Some(body) = child.child_by_field_name("body")
        {
            walk_scope(parsed, body, findings);
        }
    } else if child.child_count() > 0 && !is_non_use_item(kind) && may_have_pub_wildcard(parsed.node_text(child)) {
        walk_scope(parsed, child, findings);
    }
}

pub(super) fn rust_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test
        || is_rust_test_support(&parsed.path)
        || is_prelude_file(&parsed.path)
        || !may_have_pub_wildcard(&parsed.text)
    {
        return Vec::new();
    }
    let mut findings = Vec::new();
    walk_scope(parsed, parsed.root(), &mut findings);
    findings
}
