use super::super::model::INFERRED_CALLBACK_METHODS;
use crate::syntax::ParsedFile;
use tree_sitter::Node;

fn inferred_callback_callee<'tree>(function: Node<'tree>) -> Option<Node<'tree>> {
    let args = function.parent().filter(|parent| parent.kind() == "arguments")?;
    let call = args.parent().filter(|parent| parent.kind() == "call_expression")?;
    call.child_by_field_name("function")
        .filter(|callee| callee.kind() == "member_expression")
}

pub(super) fn is_inferred_callback(parsed: &ParsedFile, function: Node<'_>) -> bool {
    inferred_callback_callee(function).is_some_and(|callee| {
        INFERRED_CALLBACK_METHODS
            .split(' ')
            .any(|method| parsed.text_of(callee.child_by_field_name("property")) == Some(method))
    })
}
