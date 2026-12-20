use super::{CHECK_ID, FUNCTION_KINDS, Finding, JSX_KINDS, Node, ParsedFile, Severity, TERNARY_FIX, check_finding};

fn has_ternary_ancestor(node: Node<'_>) -> bool {
    let mut holder = node.parent();
    while let Some(current) = holder {
        if FUNCTION_KINDS.contains(&current.kind()) {
            return false;
        }
        if current.kind() == "ternary_expression" {
            return true;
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

fn branch_has_jsx(branch: Option<Node<'_>>) -> bool {
    let Some(branch) = branch else {
        return false;
    };
    if FUNCTION_KINDS.contains(&branch.kind()) {
        return false;
    }
    if JSX_KINDS.contains(&branch.kind()) {
        return true;
    }
    let mut cursor = branch.walk();
    if !cursor.goto_first_child() {
        return false;
    }
    let root_id = branch.id();
    loop {
        let node = cursor.node();
        if JSX_KINDS.contains(&node.kind()) {
            return true;
        }
        let descend = !FUNCTION_KINDS.contains(&node.kind());
        if !advance_branch(&mut cursor, root_id, descend) {
            return false;
        }
    }
}

pub(super) fn nested_jsx_ternary_finding(parsed: &ParsedFile, ternary: Node<'_>) -> Option<Finding> {
    if !has_ternary_ancestor(ternary) {
        return None;
    }
    let consequence = ternary.child_by_field_name("consequence");
    let alternative = ternary.child_by_field_name("alternative");
    (branch_has_jsx(consequence) || branch_has_jsx(alternative)).then(|| {
        check_finding!(
            parsed,
            ternary,
            Severity::Warning,
            format!("nested JSX ternary expression; {TERNARY_FIX}")
        )
    })
}
