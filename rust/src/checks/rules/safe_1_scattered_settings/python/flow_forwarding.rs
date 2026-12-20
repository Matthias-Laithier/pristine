use super::super::rules::{is_command_runner_callee, is_settings_module_target, is_subprocess_callee};
use super::env_state_at;
use super::flow_sources::{call_callee, is_env_source_expr, qualified_callee};
pub(crate) use super::imports::{bindings_at, split_local_import_targets};
use super::syntax::is_in_pytest_hook;
use super::types::{Bindings, EnvScopes, INSPECTION_BUILTINS, LocalBindings, WRAPPER_CALLS};
use crate::checks::boundaries::data_flow::common::py_first_non_comment;
use crate::checks::rules::safe_1_scattered_settings::shared::NodeCache;
use crate::syntax::{ParsedFile, line_of, named_children};
use rustc_hash::FxHashSet;
use tree_sitter::Node;

fn is_exempt_forward(callee: &str, qualified: Option<&str>, shadowed: &FxHashSet<String>) -> bool {
    let head = callee.split('.').next().unwrap_or_default();
    if !shadowed.contains(head)
        && (INSPECTION_BUILTINS.contains(&callee)
            || WRAPPER_CALLS.contains(&callee)
            || qualified.is_some_and(|qualified| WRAPPER_CALLS.contains(&qualified)))
    {
        return true;
    }
    if callee.ends_with(".update")
        && (qualified.is_none() || matches!(qualified, Some("os.environ.update" | "os.environb.update")))
    {
        return true;
    }
    is_subprocess_callee(callee, qualified) || is_settings_module_target(qualified, '.', false)
}

fn arg_value(arg: Node<'_>) -> Option<Node<'_>> {
    if arg.kind() == "keyword_argument" {
        return arg.child_by_field_name("value");
    }
    if arg.kind() == "dictionary_splat" {
        return py_first_non_comment(arg);
    }
    Some(arg)
}

fn forwarded_arg_values<'tree>(
    parsed: &ParsedFile,
    call: Node<'tree>,
    exempt_env_kw: bool,
) -> Vec<Option<Node<'tree>>> {
    let Some(args) = call.child_by_field_name("arguments") else {
        return Vec::new();
    };
    named_children(args)
        .into_iter()
        .filter(|arg| {
            !(exempt_env_kw
                && arg.kind() == "keyword_argument"
                && parsed.text_of(arg.child_by_field_name("name")) == Some("env"))
        })
        .map(arg_value)
        .collect()
}

fn forward_qualified_callee(callee: &str, bindings: &Bindings, shadowed: &FxHashSet<String>) -> Option<String> {
    let head = callee.split('.').next().unwrap_or_default();
    if shadowed.contains(head) {
        None
    } else {
        qualified_callee(callee, bindings)
    }
}

fn forwarded_call_line(
    parsed: &ParsedFile,
    call: Node<'_>,
    module_bindings: &Bindings,
    local_bindings: &LocalBindings,
    scopes: &EnvScopes<'_>,
    env_names: &FxHashSet<String>,
    has_os: bool,
) -> Option<usize> {
    let callee = call_callee(parsed, call);
    let values = forwarded_arg_values(parsed, call, is_command_runner_callee(&callee));
    let bindings = bindings_at(call, module_bindings, local_bindings);
    let no_shadowing = FxHashSet::default();
    values
        .iter()
        .any(|value| is_env_source_expr(parsed, *value, &bindings, env_names, true, &no_shadowing))
        .then_some(())?;
    let (_, proven, shadowed) = env_state_at(parsed, call, scopes);
    let qualified = forward_qualified_callee(&callee, &bindings, &shadowed);
    (!is_exempt_forward(&callee, qualified.as_deref(), &shadowed)).then_some(())?;
    values
        .iter()
        .any(|value| is_env_source_expr(parsed, *value, &bindings, &proven, has_os, &shadowed))
        .then(|| line_of(call))
}

pub(crate) fn forwarded_environ_lines(
    parsed: &ParsedFile,
    module_bindings: &Bindings,
    local_bindings: &LocalBindings,
    scopes: &EnvScopes<'_>,
    env_names: &FxHashSet<String>,
    has_os: bool,
    nodes: &NodeCache<'_>,
) -> Vec<usize> {
    let has_pytest = parsed.text.contains("pytest_");
    nodes
        .nodes(&["call"])
        .filter(|call| !has_pytest || !is_in_pytest_hook(parsed, *call))
        .filter_map(|call| {
            forwarded_call_line(parsed, call, module_bindings, local_bindings, scopes, env_names, has_os)
        })
        .collect()
}
