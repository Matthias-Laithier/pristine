mod flow;
mod imports;
mod model;
mod param_pattern;
mod params;
mod reads;
mod scope_build;
mod scope_names;
mod scope_record;
mod scope_timeline;
mod syntax;

use super::rules::is_settings_file;
use super::shared::has_env_marker;
use super::shared::params_mention_environment;
use super::shared::{NodeCache, sorted_lines};
use crate::clients::script_calls::{ScriptScopes, script_bindings};
use crate::syntax::{FUNCTION_KINDS, ParsedFile};
use imports::import_require_bindings;
use model::AMBIENT_DECLARATION_SUFFIXES;
use model::Bindings;
pub(crate) use params::seed_fn_param_events;
use reads::{
    ScriptReadContext, destructured_env_lines, destructured_param_lines, in_operator_lines, is_script_node_read,
    map_get_lines, module_script_string_constants,
};
use rustc_hash::FxHashSet;
use scope_build::build_script_scopes;
use scope_record::has_any_env_vars;

fn is_ambient(parsed: &ParsedFile, has_env: bool) -> bool {
    parsed.is_test
        || AMBIENT_DECLARATION_SUFFIXES
            .iter()
            .any(|suffix| parsed.path.ends_with(suffix))
        || is_settings_file(parsed, true)
        || (!has_env && !parsed.text.contains("ProcessEnv"))
}

fn script_binding_map(parsed: &ParsedFile, nodes: &NodeCache<'_>) -> Bindings {
    let mut bindings: Bindings = script_bindings(parsed).into_iter().collect();
    bindings.extend(import_require_bindings(parsed, nodes));
    bindings
}

fn has_process_source(parsed: &ParsedFile, bindings: &Bindings, has_env: bool) -> bool {
    (has_env && super::has_process_ident(&parsed.text))
        || bindings
            .values()
            .any(|value| matches!(value.as_str(), "process/env" | "node:process/env"))
}

fn member_lines(
    parsed: &ParsedFile,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    table: &model::ScopeTable,
    nodes: &NodeCache<'_>,
    constants: &Bindings,
    context: ScriptReadContext<'_>,
) -> FxHashSet<usize> {
    nodes
        .nodes(&["member_expression"])
        .chain(nodes.nodes(&["subscript_expression"]))
        .filter(|node| is_script_node_read(parsed, *node, bindings, scopes, table, constants, context))
        .map(|node| crate::syntax::line_of(node))
        .collect()
}

struct ScriptReadInput<'a> {
    parsed: &'a ParsedFile,
    bindings: &'a Bindings,
    table: &'a model::ScopeTable,
    nodes: &'a NodeCache<'a>,
    has_env_vars: bool,
}

impl ScriptReadInput<'_> {
    fn collect_lookup_reads(&self, scopes: &mut ScriptScopes, constants: &Bindings) -> FxHashSet<usize> {
        let mut lines: FxHashSet<usize> = destructured_env_lines(
            self.parsed,
            self.bindings,
            scopes,
            self.table,
            self.nodes,
            self.has_env_vars,
        )
        .into_iter()
        .collect();
        lines.extend(map_get_lines(
            self.parsed,
            self.bindings,
            scopes,
            self.table,
            constants,
            self.nodes,
            self.has_env_vars,
        ));
        lines
    }

    fn collect_operator_reads(&self, scopes: &mut ScriptScopes, constants: &Bindings) -> Vec<usize> {
        in_operator_lines(
            self.parsed,
            self.bindings,
            scopes,
            self.table,
            constants,
            self.nodes,
            self.has_env_vars,
        )
    }

    fn collect_forwarded_reads(
        &self,
        scopes: &mut ScriptScopes,
        env_names: &FxHashSet<String>,
        proc_names: &FxHashSet<String>,
    ) -> Vec<usize> {
        flow::forwarded_process_env_lines(
            self.parsed,
            self.bindings,
            scopes,
            (self.table, self.has_env_vars),
            self.nodes,
            env_names,
            proc_names,
        )
    }

    fn collect_reads(&self, scopes: &mut ScriptScopes) -> FxHashSet<usize> {
        let (env_names, proc_names) = scope_record::all_script_env_names(self.table);
        let constants = module_script_string_constants(self.parsed, self.nodes);
        let context = ScriptReadContext {
            has_env_vars: self.has_env_vars,
            env_names: &env_names,
            proc_names: &proc_names,
        };
        let mut lines = self.collect_lookup_reads(scopes, &constants);
        lines.extend(self.collect_operator_reads(scopes, &constants));
        lines.extend(self.collect_forwarded_reads(scopes, &env_names, &proc_names));
        lines.extend(member_lines(
            self.parsed,
            self.bindings,
            scopes,
            self.table,
            self.nodes,
            &constants,
            context,
        ));
        lines
    }
}

pub fn script_read_lines(parsed: &ParsedFile) -> Vec<usize> {
    let has_env = has_env_marker(&parsed.text);
    if is_ambient(parsed, has_env) {
        return Vec::new();
    }
    let nodes = NodeCache::new(parsed);
    let bindings = script_binding_map(parsed, &nodes);
    let has_process = has_process_source(parsed, &bindings, has_env);
    if !has_process && !params_mention_environment(parsed, &nodes, FUNCTION_KINDS) {
        return Vec::new();
    }
    let mut scopes = ScriptScopes::new();
    let table = build_script_scopes(parsed, &bindings, &mut scopes, &nodes);
    let has_env_vars = has_any_env_vars(&table);
    let mut lines: FxHashSet<usize> =
        destructured_param_lines(parsed, &bindings, &mut scopes, &table, &nodes, has_env_vars)
            .into_iter()
            .collect();
    if has_process || has_env_vars {
        let input = ScriptReadInput {
            parsed,
            bindings: &bindings,
            table: &table,
            nodes: &nodes,
            has_env_vars,
        };
        lines.extend(input.collect_reads(&mut scopes));
    }
    sorted_lines(lines)
}
