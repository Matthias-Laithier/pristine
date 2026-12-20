mod consts;
mod context;
mod jsx;
#[cfg(test)]
pub mod tests;

use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of};

pub use consts::{
    CLASS_HELPER_NAMES, COMPARISON_OPS, DECLARATION_SUFFIXES, DEFAULT_EXPORT_LABEL, HOC_WRAPPERS, JSX_LANGUAGES,
    JSX_OPENING_KINDS, JsxAttrs, LazySet, Names, NodeMap, SCRIPT_FN_KINDS, SCRIPT_LANGUAGES_SET, TS_LANGUAGES,
};
pub use context::{ScopeRole, ScriptContext};
pub use jsx::{
    callee_text, enclosing_body_function, has_hook_token, has_spread_props, in_class_context, is_eligible,
    is_hook_name, is_static_template, jsx_attr, jsx_attributes, non_comment_children, tag_name, text_of,
    unwrap_hoc_holder, unwrap_parens,
};
#[cfg(test)]
pub(crate) use tests::{test_cases, test_empty_cases};

#[inline]
pub fn finding(
    parsed: &ParsedFile,
    node: Node<'_>,
    check_id: &'static str,
    severity: Severity,
    message: impl Into<String>,
) -> Finding {
    Finding::code(parsed.path.clone(), line_of(node), check_id, severity, message)
}

macro_rules! check_finding {
    ($parsed:expr, $node:expr, $severity:expr, $message:expr $(,)?) => {
        $crate::checks::boundaries::frontend_a::common::finding($parsed, $node, CHECK_ID, $severity, $message)
    };
}
pub(crate) use check_finding;

macro_rules! lazy_set {
    ($text:expr $(,)?) => {
        ::std::sync::LazyLock::new(|| $text.split_whitespace().collect())
    };
}
pub(crate) use lazy_set;

pub fn outer_nodes<'a>(mut node: Node<'a>, kinds: &[&str]) -> Node<'a> {
    while let Some(parent) = node.parent().filter(|parent| kinds.contains(&parent.kind())) {
        node = parent;
    }
    node
}

pub fn parent_member_call<'a>(node: Node<'a>, kinds: &[&str]) -> Option<(Node<'a>, Node<'a>)> {
    let current = outer_nodes(node, kinds);
    let member = current.parent()?;
    if member.kind() != "member_expression" || member.child_by_field_name("object") != Some(current) {
        return None;
    }
    let call = member.parent()?;
    (call.kind() == "call_expression" && call.child_by_field_name("function") == Some(member)).then_some((member, call))
}
