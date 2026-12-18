mod flow_forwarding;
mod flow_sources;
mod imports;
mod read_line;
mod read_parts;
mod scopes;
mod settings;
mod syntax;
mod types;

use crate::checks::boundaries::data_flow::scattered_settings::branches::PY_FN_KINDS;
use crate::checks::boundaries::data_flow::scattered_settings::rules::is_settings_file;
use crate::checks::boundaries::data_flow::scattered_settings::shared::{
    NodeCache, params_mention_environment, sorted_lines,
};
use crate::syntax::ParsedFile;
use flow_forwarding::forwarded_environ_lines;
use imports::{any_os_binding, bindings_at, scoped_import_bindings};
use read_line::{PythonReadAvailability, ReadCtx, node_read_line};
use rustc_hash::FxHashSet;
pub use scopes::{PyBodyContext, build_python_scopes, has_any_env_vars};
pub(crate) use scopes::{all_python_env_names, env_state_at};
use settings::defines_settings_class;
use syntax::{is_in_pytest_hook, module_string_constants};
pub use types::{Bindings, ENV_INFERRED, ENV_NONE, ENV_PROVEN, EnvEvents, EnvScopes, LocalBindings};

fn node_lines(
    ctx: &ReadCtx<'_, '_>,
    nodes: &NodeCache<'_>,
    availability: PythonReadAvailability,
    module_bindings: &Bindings,
    local_bindings: &LocalBindings,
) -> FxHashSet<usize> {
    nodes
        .nodes(&["call", "subscript", "comparison_operator"])
        .filter(|node| !is_in_pytest_hook(ctx.parsed, *node))
        .filter_map(|node| {
            let node_bindings = bindings_at(node, module_bindings, local_bindings);
            node_read_line(ctx, node, &node_bindings, availability)
        })
        .collect()
}

fn import_scan(parsed: &ParsedFile, nodes: &NodeCache<'_>) -> Option<(Bindings, LocalBindings)> {
    let (module_bindings, local_bindings) = scoped_import_bindings(parsed, nodes);
    (!defines_settings_class(parsed, &module_bindings, nodes)).then_some((module_bindings, local_bindings))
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
    fn direct_lines(&self, availability: PythonReadAvailability) -> FxHashSet<usize> {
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
        )
    }

    fn forwarded_lines(&self, has_os: bool) -> Vec<usize> {
        forwarded_environ_lines(
            self.parsed,
            self.module_bindings,
            self.local_bindings,
            self.scopes,
            self.env_names,
            has_os,
            self.nodes,
        )
    }
}

fn python_scan<'a>(parsed: &'a ParsedFile, nodes: &NodeCache<'a>) -> Option<(Bindings, LocalBindings, bool)> {
    let (module_bindings, local_bindings) = import_scan(parsed, nodes)?;
    let has_os = any_os_binding(&module_bindings, &local_bindings);
    has_env_mentions(parsed, nodes, has_os).then_some((module_bindings, local_bindings, has_os))
}

pub fn python_read_lines(parsed: &ParsedFile) -> Vec<usize> {
    if parsed.is_test || is_settings_file(parsed, false) {
        return Vec::new();
    }
    let nodes = NodeCache::new(parsed);
    let Some((module_bindings, local_bindings, has_os)) = python_scan(parsed, &nodes) else {
        return Vec::new();
    };
    let scopes = build_python_scopes(parsed, &module_bindings, &local_bindings, has_os, &nodes);
    let has_env_vars = has_any_env_vars(&scopes);
    if !has_os && !has_env_vars {
        return Vec::new();
    }
    let env_names = all_python_env_names(&scopes, &module_bindings, &local_bindings);
    let availability = PythonReadAvailability { has_os, has_env_vars };
    let input = ReadInput {
        parsed,
        nodes: &nodes,
        module_bindings: &module_bindings,
        local_bindings: &local_bindings,
        scopes: &scopes,
        env_names: &env_names,
    };
    let mut lines = input.direct_lines(availability);
    lines.extend(input.forwarded_lines(has_os));
    sorted_lines(lines)
}
