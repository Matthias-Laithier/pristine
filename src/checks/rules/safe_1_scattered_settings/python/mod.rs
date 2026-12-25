mod flow_forwarding;
mod flow_sources;
mod imports;
mod read_line;
mod read_parts;
mod scopes;
mod settings;
mod syntax;
mod types;

use crate::checks::boundaries::data_flow::common::unwrap_parens;
use crate::checks::rules::safe_1_scattered_settings::branches::PY_FN_KINDS;
use crate::checks::rules::safe_1_scattered_settings::shared::{NodeCache, params_mention_environment, sorted_lines};
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{Language, ParsedFile};
use flow_forwarding::forwarded_environ_lines;
use imports::{any_os_binding, bindings_at, os_binding_heads, scoped_import_bindings};
use read_line::{PythonReadAvailability, ReadCtx, node_read_line, python_key_may_be_app_setting};
use rustc_hash::FxHashSet;
pub(crate) use scopes::{all_python_env_names, env_state_at};
use scopes::{build_python_scopes, has_any_env_vars};
use settings::defines_settings_class;
use syntax::{is_in_pytest_hook, module_string_constants};
use tree_sitter::Node;
use types::{Bindings, EnvScopes, LocalBindings, PyFileFlags};

fn leftmost_head<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    let mut cur = unwrap_parens(Some(node))?;
    let object_field = field_ids(Language::Python).object;
    while cur.kind() == "attribute" {
        cur = unwrap_parens(child_by_field_id(cur, object_field))?;
    }
    (cur.kind() == "identifier").then(|| parsed.node_text(cur))
}

fn call_may_be_read(parsed: &ParsedFile, call: Node<'_>, os_heads: &FxHashSet<&str>) -> bool {
    let fields = field_ids(Language::Python);
    let Some(function) = unwrap_parens(child_by_field_id(call, fields.function)) else {
        return false;
    };
    match function.kind() {
        "identifier" => os_heads.contains(parsed.node_text(function)),
        "attribute" => {
            let attr = parsed.text_of(child_by_field_id(function, fields.attribute));
            matches!(attr, Some("get" | "pop" | "setdefault"))
                || leftmost_head(parsed, function).is_some_and(|head| os_heads.contains(head))
        }
        _ => false,
    }
}

fn subscript_may_be_read(ctx: &ReadCtx<'_, '_>, node: Node<'_>, os_heads: &FxHashSet<&str>) -> bool {
    let fields = field_ids(Language::Python);
    let key = node.child_by_field_name("subscript");
    if !python_key_may_be_app_setting(ctx.parsed, key, ctx.constants) {
        return false;
    }
    let Some(value) = unwrap_parens(child_by_field_id(node, fields.value)) else {
        return false;
    };
    match value.kind() {
        "identifier" => ctx.env_names.contains(ctx.parsed.node_text(value)),
        "attribute" => leftmost_head(ctx.parsed, value).is_some_and(|head| os_heads.contains(head)),
        _ => true,
    }
}

fn node_may_be_read(ctx: &ReadCtx<'_, '_>, node: Node<'_>, os_heads: &FxHashSet<&str>) -> bool {
    match node.kind() {
        "call" => call_may_be_read(ctx.parsed, node, os_heads),
        "subscript" => subscript_may_be_read(ctx, node, os_heads),
        _ => true,
    }
}

fn node_lines(
    ctx: &ReadCtx<'_, '_>,
    nodes: &NodeCache<'_>,
    availability: PythonReadAvailability,
    module_bindings: &Bindings,
    local_bindings: &LocalBindings,
    os_heads: &FxHashSet<&str>,
    has_pytest: bool,
) -> FxHashSet<usize> {
    nodes
        .nodes(&["call", "subscript", "comparison_operator"])
        .filter(|node| node_may_be_read(ctx, *node, os_heads))
        .filter_map(|node| {
            let node_bindings = bindings_at(node, module_bindings, local_bindings);
            let line = node_read_line(ctx, node, &node_bindings, availability, has_pytest)?;
            (!has_pytest || !is_in_pytest_hook(ctx.parsed, node)).then_some(line)
        })
        .collect()
}

fn has_env_mentions(parsed: &ParsedFile, nodes: &NodeCache<'_>, has_os: bool) -> bool {
    let has_os_source = has_os
        && ["environ", "Environ", "getenv"]
            .iter()
            .any(|marker| parsed.text.contains(marker));
    has_os_source || params_mention_environment(parsed, nodes, PY_FN_KINDS)
}

struct ReadInput<'a> {
    parsed: &'a ParsedFile,
    nodes: &'a NodeCache<'a>,
    module_bindings: &'a Bindings,
    local_bindings: &'a LocalBindings,
    scopes: &'a EnvScopes<'a>,
    env_names: &'a FxHashSet<String>,
}

impl ReadInput<'_> {
    fn direct_lines(
        &self,
        availability: PythonReadAvailability,
        os_heads: &FxHashSet<&str>,
        has_pytest: bool,
    ) -> FxHashSet<usize> {
        let constants = module_string_constants(self.parsed);
        let ctx = ReadCtx {
            parsed: self.parsed,
            constants: &constants,
            scopes: self.scopes,
            env_names: self.env_names,
        };
        node_lines(
            &ctx,
            self.nodes,
            availability,
            self.module_bindings,
            self.local_bindings,
            os_heads,
            has_pytest,
        )
    }

    fn forwarded_lines(&self, has_os: bool, has_pytest: bool) -> Vec<usize> {
        forwarded_environ_lines(
            self.parsed,
            self.module_bindings,
            self.local_bindings,
            self.scopes,
            self.env_names,
            (has_os, has_pytest),
            self.nodes,
        )
    }
}

fn python_scan<'a>(parsed: &'a ParsedFile, nodes: &NodeCache<'a>) -> Option<(Bindings, LocalBindings, bool)> {
    let (module_bindings, local_bindings) = scoped_import_bindings(parsed, nodes);
    let has_os = any_os_binding(&module_bindings, &local_bindings);
    if !has_env_mentions(parsed, nodes, has_os) || defines_settings_class(parsed, &module_bindings, nodes) {
        return None;
    }
    Some((module_bindings, local_bindings, has_os))
}

pub(super) fn python_read_lines(parsed: &ParsedFile) -> Vec<usize> {
    let nodes = NodeCache::new(parsed);
    let Some((module_bindings, local_bindings, has_os)) = python_scan(parsed, &nodes) else {
        return Vec::new();
    };
    let flags = PyFileFlags::from_text(&parsed.text);
    let scopes = build_python_scopes(parsed, &module_bindings, &local_bindings, has_os, flags, &nodes);
    let has_env_vars = has_any_env_vars(&scopes);
    if !has_os && !has_env_vars {
        return Vec::new();
    }
    let env_names = all_python_env_names(&scopes, &module_bindings, &local_bindings);
    let os_heads = os_binding_heads(&module_bindings, &local_bindings);
    let availability = PythonReadAvailability { has_os, has_env_vars };
    let input = ReadInput {
        parsed,
        nodes: &nodes,
        module_bindings: &module_bindings,
        local_bindings: &local_bindings,
        scopes: &scopes,
        env_names: &env_names,
    };
    let mut lines = input.direct_lines(availability, &os_heads, flags.has_pytest);
    lines.extend(input.forwarded_lines(has_os, flags.has_pytest));
    sorted_lines(lines)
}
