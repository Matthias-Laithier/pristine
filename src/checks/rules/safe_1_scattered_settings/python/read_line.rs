use super::super::rules::{is_app_setting, is_upper_app_setting};
use super::env_state_at;
use super::flow_sources::is_env_source_expr;
use super::read_parts::{is_written_subscript, read_subject_and_key};
use super::syntax::{is_locally_shadowed, resolved_constant_key};
use super::types::Bindings;
use crate::checks::boundaries::data_flow::common::unwrap_parens;
use crate::syntax::{ParsedFile, line_of};
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

fn resolved_py_key(ctx: &ReadCtx<'_, '_>, node: Node<'_>, key_node: Option<Node<'_>>) -> Option<String> {
    let local_shadowed = unwrap_parens(key_node)
        .filter(|ident| ident.kind() == "identifier")
        .is_some_and(|ident| is_locally_shadowed(ctx.parsed, node, ctx.parsed.node_text(ident), ctx.scopes));
    (!local_shadowed)
        .then(|| resolved_constant_key(ctx.parsed, key_node, ctx.constants))
        .flatten()
}

pub(super) fn python_key_may_be_app_setting(
    parsed: &ParsedFile,
    key: Option<Node<'_>>,
    constants: &FxHashMap<String, Node<'_>>,
) -> bool {
    unwrap_parens(key).is_some_and(|key| {
        key.kind() == "identifier"
            || resolved_constant_key(parsed, Some(key), constants).is_some_and(|key| is_app_setting(&key))
    })
}

#[derive(Clone, Copy)]
pub(crate) struct PythonReadAvailability {
    pub(crate) has_os: bool,
    pub(crate) has_env_vars: bool,
}

fn subject_is_env(
    parsed: &ParsedFile,
    subject: Option<Node<'_>>,
    bindings: &Bindings,
    names: &FxHashSet<String>,
    has_os: bool,
    shadowed: &FxHashSet<String>,
) -> bool {
    subject.is_some_and(|subject| is_env_source_expr(parsed, Some(subject), bindings, names, has_os, shadowed))
}

pub(crate) struct ReadCtx<'a, 'tree> {
    pub(crate) parsed: &'a ParsedFile,
    pub(crate) constants: &'a FxHashMap<String, Node<'tree>>,
    pub(crate) scopes: &'a super::types::EnvScopes<'tree>,
    pub(crate) env_names: &'a FxHashSet<String>,
}

fn early_read<'tree>(
    ctx: &ReadCtx<'_, 'tree>,
    node: Node<'tree>,
    bindings: &Bindings,
) -> Option<(Option<Node<'tree>>, Option<Node<'tree>>, bool)> {
    let no_shadowing = FxHashSet::default();
    let read = read_subject_and_key(ctx.parsed, node, bindings, &no_shadowing);
    let (subject, key_node, is_direct_call) = read;
    let may_read = python_key_may_be_app_setting(ctx.parsed, key_node, ctx.constants)
        && (is_direct_call || subject_is_env(ctx.parsed, subject, bindings, ctx.env_names, true, &no_shadowing));
    (may_read && (node.kind() != "subscript" || !is_written_subscript(node))).then_some(read)
}

pub(crate) fn node_read_line(
    ctx: &ReadCtx<'_, '_>,
    node: Node<'_>,
    bindings: &Bindings,
    availability: PythonReadAvailability,
    has_pytest: bool,
) -> Option<usize> {
    let (subject, key_node, is_direct_call) = early_read(ctx, node, bindings)?;
    let (active, proven, shadowed) = env_state_at(ctx.parsed, node, ctx.scopes, has_pytest);
    let (subject, key_node, is_direct_call) = if is_direct_call && !shadowed.is_empty() {
        read_subject_and_key(ctx.parsed, node, bindings, &shadowed)
    } else {
        (subject, key_node, is_direct_call)
    };
    let key = resolved_py_key(ctx, node, key_node)?;
    let has_os = availability.has_os;
    if (has_os && is_direct_call) || subject_is_env(ctx.parsed, subject, bindings, &proven, has_os, &shadowed) {
        return is_app_setting(&key).then(|| line_of(node));
    }
    upper_setting_read(ctx, node, subject, bindings, (&active, &shadowed), availability, &key)
}

fn upper_setting_read(
    ctx: &ReadCtx<'_, '_>,
    node: Node<'_>,
    subject: Option<Node<'_>>,
    bindings: &Bindings,
    names: (&FxHashSet<String>, &FxHashSet<String>),
    availability: PythonReadAvailability,
    key: &str,
) -> Option<usize> {
    let (active, shadowed) = names;
    let has_os = availability.has_os;
    ((availability.has_env_vars || has_os)
        && subject.is_some()
        && is_upper_app_setting(key, true)
        && subject_is_env(ctx.parsed, subject, bindings, active, has_os, shadowed))
    .then(|| line_of(node))
}
