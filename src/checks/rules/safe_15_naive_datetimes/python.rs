use tree_sitter::Node;

use super::{CHECK_ID, LOCAL_RESULT_USES, NAIVE_CALLS, PASS_THROUGH_KINDS, SCOPE_KINDS};
use crate::checks::core::values::{finding, scope_of};
use crate::reports::findings::Finding;
use crate::syntax::calls::compact_str;
use crate::syntax::fields::{FieldIds, child_by_field_id, field_ids};
use crate::syntax::parsing::typed_subtree_nodes;
use crate::syntax::python_calls::{has_bound, qualified_callee};
use crate::syntax::{Language, ParsedFile, line_of, named_children, node_text};

fn attribute_use<'a>(parsed: &'a ParsedFile, fields: &FieldIds, value: Node<'a>) -> Option<&'a str> {
    let holder = std::iter::successors(value.parent(), |current| current.parent())
        .find(|current| !PASS_THROUGH_KINDS.contains(&parsed.kind_of(*current)))?;
    child_by_field_id(holder, fields.attribute).map(|attribute| node_text(&parsed.text, attribute))
}

fn assigned_uses<'a>(
    parsed: &'a ParsedFile,
    fields: &FieldIds,
    scope: Node<'a>,
    target: Node<'a>,
) -> impl Iterator<Item = Option<&'a str>> {
    let target_text = node_text(&parsed.text, target);
    typed_subtree_nodes(scope, &["identifier"])
        .into_iter()
        .filter(move |node| node.id() != target.id())
        .filter(move |node| node_text(&parsed.text, *node) == target_text)
        .filter(move |node| {
            !node
                .parent()
                .and_then(|parent| child_by_field_id(parent, fields.attribute))
                .is_some_and(|attribute| attribute.id() == node.id())
        })
        .map(move |node| attribute_use(parsed, fields, node))
}

fn is_local_result(attribute: Option<&str>) -> bool {
    attribute.is_some_and(|attribute| LOCAL_RESULT_USES.contains(&attribute))
}

fn is_local_time_use(parsed: &ParsedFile, fields: &FieldIds, call: Node<'_>, local_results: bool) -> bool {
    if !local_results {
        return false;
    }
    let target = call
        .parent()
        .filter(|parent| parsed.kind_of(*parent) == "assignment")
        .and_then(|assignment| child_by_field_id(assignment, fields.left))
        .filter(|target| parsed.kind_of(*target) == "identifier");
    let Some(target) = target else {
        return is_local_result(attribute_use(parsed, fields, call));
    };
    let scope = scope_of(call, SCOPE_KINDS).unwrap_or(call);
    let mut uses = assigned_uses(parsed, fields, scope, target).peekable();
    if uses.peek().is_none() {
        return is_local_result(attribute_use(parsed, fields, call));
    }
    uses.all(is_local_result)
}

pub(super) fn findings_for_calls(parsed: &ParsedFile, calls: &[Node<'_>]) -> Vec<Finding> {
    let bindings = parsed.import_bindings();
    let fields = field_ids(Language::Python);
    calls
        .iter()
        .filter_map(|&node| {
            let function = child_by_field_id(node, fields.function)?;
            let callee = compact_str(parsed.node_text(function));
            let qualified = qualified_callee(callee.as_ref(), &bindings)?;
            let (call, local_results) = NAIVE_CALLS
                .iter()
                .find_map(|(name, call, local)| (*name == qualified).then_some((call, *local)))?;
            let arguments = child_by_field_id(node, fields.arguments).map_or_else(Vec::new, named_children);
            if has_bound(parsed.text.as_str(), &arguments, call)
                || is_local_time_use(parsed, fields, node, local_results)
            {
                return None;
            }
            let message = format!("'{callee}()' creates a naive datetime for an instant; {}", call.fix);
            Some(finding(parsed, line_of(node), CHECK_ID, call.severity, message))
        })
        .collect()
}
