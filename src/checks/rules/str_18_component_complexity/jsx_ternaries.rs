use memchr::memchr;

use super::{CHECK_ID, FUNCTION_KINDS, Finding, JSX_KINDS, Node, ParsedFile, Severity, TERNARY_FIX, check_finding};
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{Language, kind_name};

fn has_ternary_ancestor(node: Node<'_>, language: Language, ternary_id: u16) -> bool {
    let mut holder = node.parent();
    while let Some(current) = holder {
        let id = current.kind_id();
        if id == ternary_id {
            return true;
        }
        if FUNCTION_KINDS.contains(&kind_name(language, id)) {
            return false;
        }
        holder = current.parent();
    }
    false
}

fn advance_branch(cursor: &mut tree_sitter::TreeCursor<'_>, root_id: usize, descend: bool) -> bool {
    if descend && cursor.goto_first_child() {
        return true;
    }
    loop {
        if cursor.goto_next_sibling() {
            return true;
        }
        if !cursor.goto_parent() || cursor.node().id() == root_id {
            return false;
        }
    }
}

fn may_contain_jsx(bytes: &[u8], node: Node<'_>) -> bool {
    memchr(b'<', &bytes[node.start_byte()..node.end_byte()]).is_some()
}

fn branch_has_jsx(bytes: &[u8], language: Language, branch: Option<Node<'_>>) -> bool {
    let Some(branch) = branch.filter(|node| may_contain_jsx(bytes, *node)) else {
        return false;
    };
    let branch_kind = kind_name(language, branch.kind_id());
    if FUNCTION_KINDS.contains(&branch_kind) {
        return false;
    }
    if JSX_KINDS.contains(&branch_kind) {
        return true;
    }
    let mut cursor = branch.walk();
    if !cursor.goto_first_child() {
        return false;
    }
    let root_id = branch.id();
    loop {
        let kind = kind_name(language, cursor.node().kind_id());
        if JSX_KINDS.contains(&kind) {
            return true;
        }
        if !advance_branch(&mut cursor, root_id, !FUNCTION_KINDS.contains(&kind)) {
            return false;
        }
    }
}

pub(super) fn nested_jsx_ternary_finding(parsed: &ParsedFile, ternary: Node<'_>, ternary_id: u16) -> Option<Finding> {
    let bytes = parsed.bytes();
    if !may_contain_jsx(bytes, ternary) {
        return None;
    }
    let fields = field_ids(parsed.language);
    let consequence = child_by_field_id(ternary, fields.consequence);
    let alternative = child_by_field_id(ternary, fields.alternative);
    if !branch_has_jsx(bytes, parsed.language, consequence) && !branch_has_jsx(bytes, parsed.language, alternative) {
        return None;
    }
    has_ternary_ancestor(ternary, parsed.language, ternary_id).then(|| {
        check_finding!(
            parsed,
            ternary,
            Severity::Warning,
            format!("nested JSX ternary expression; {TERNARY_FIX}")
        )
    })
}
