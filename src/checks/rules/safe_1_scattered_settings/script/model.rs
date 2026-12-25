use crate::checks::rules::safe_1_scattered_settings::shared::{TimelineEntry, ancestors, latest_entry_before};
use crate::clients::script_calls::ScriptScopes;
use crate::syntax::ParsedFile;
use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::LazyLock;
use tree_sitter::Node;

pub const ENV_NONE: i32 = 0;
pub const ENV_INFERRED: i32 = 1;
pub const ENV_PROVEN: i32 = 2;
pub const DECLARING_SCOPES: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "program",
    "statement_block",
    "catch_clause",
    "for_statement",
    "for_in_statement",
    "switch_body",
];
pub(crate) const UNWRAP_EXPR_KINDS: &[&str] = &[
    "parenthesized_expression",
    "non_null_expression",
    "as_expression",
    "satisfies_expression",
];
pub(crate) const PROCESS_TARGETS: &[&str] = &["process", "node:process", "process/default", "node:process/default"];
pub(crate) const PROCESS_ENV_IMPORT_TARGETS: &[&str] = &["process/env", "node:process/env"];
pub(crate) const PROCESS_REQUIRE_SOURCES: &[&str] = &["process", "node:process"];
pub(crate) const GLOBAL_OWNERS: &[&str] = &["globalThis", "global"];
pub(crate) const OBJECT_WRAP_CALLS: &[&str] = &["Object.assign", "Object.freeze", "Object.seal", "structuredClone"];
pub(crate) const FALLBACK_OPERATORS: &[&str] = &["??", "||"];
pub(crate) const SCRIPT_NON_MAPPING_LITERALS: &[&str] =
    &["string", "template_string", "number", "true", "false", "array"];
pub(crate) const LOGICAL_ASSIGN_OPS: &[&str] = &["??=", "||="];
pub(crate) const OBJECT_ASSIGN_MIN_ARGS: usize = 2;
pub(crate) const SAFE_OBJECT_CALLS: &str = "Array.isArray Boolean Object.defineProperties Object.defineProperty Object.keys \
    Object.values Object.entries Object.is Object.hasOwn Object.getOwnPropertyNames Object.getPrototypeOf \
    Object.prototype.hasOwnProperty.call Reflect.deleteProperty Reflect.ownKeys Reflect.set";
pub(crate) const PROCESS_ENV_TYPES: &[&str] = &["NodeJS.ProcessEnv", "ProcessEnv"];
pub(crate) const STRING_VAL_TOKENS: &[&str] = &["string", "undefined", "null"];
pub(crate) const NULLISH_TYPES: &[&str] = &["undefined", "null"];
pub(crate) const SCRIPT_ASSIGN_KINDS: &[&str] = &["assignment_expression", "augmented_assignment_expression"];
pub(crate) const WRITE_PATTERN_KINDS: &str = "pair_pattern object_pattern array_pattern assignment_pattern rest_pattern \
                                              parenthesized_expression";
pub(crate) const INFERRED_CALLBACK_METHODS: &str = "refine superRefine transform check then catch from groupBy on once \
    subscribe map filter find findIndex findLast findLastIndex some every forEach flatMap reduce reduceRight sort toSorted";
pub(crate) const MAP_LOOKUP_METHODS: &[&str] = &["get", "has"];
pub(crate) const AMBIENT_DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
pub(crate) const HANDLER_KINDS: &str =
    "variable_declarator assignment_expression augmented_assignment_expression call_expression for_in_statement";
pub(crate) static RECORD_WRAPPER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:Partial|Readonly|Required)<(.+)>$").ok());
pub(crate) static RECORD_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:Record|Map|ReadonlyMap)<string,(.+)>$").ok());
pub(crate) static INDEX_SIG_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\{(?:readonly)?\[[^:\]]+:string\]:([^;}]+);?\}$").ok());
pub(crate) type Bindings = FxHashMap<String, String>;
pub(crate) type NameSet = FxHashSet<String>;
pub type ScopeEvents = FxHashMap<String, Vec<TimelineEntry<i32>>>;
pub type ProcEvents = FxHashMap<String, Vec<TimelineEntry<bool>>>;
#[derive(Default, Clone)]
pub struct ScopeTimeline {
    pub events: ScopeEvents,
    pub procs: ProcEvents,
    pub declared: FxHashSet<String>,
}
pub type ScopeTable = FxHashMap<usize, ScopeTimeline>;
pub type CjsSourceTable = FxHashMap<usize, FxHashMap<String, (String, bool)>>;
pub type EnvState = (FxHashSet<String>, FxHashSet<String>, FxHashSet<String>);
pub type ScopeNames = FxHashMap<usize, FxHashSet<String>>;
pub(crate) type ParamEntry<'tree> = (Option<String>, Option<String>, Option<Node<'tree>>);
pub(crate) type DestructuredParamEntry<'tree> = (String, String, Option<String>, Option<Node<'tree>>);
pub(crate) struct ParamContext<'a> {
    pub(crate) parsed: &'a ParsedFile,
    pub(crate) bindings: &'a FxHashMap<String, String>,
    pub(crate) scopes: &'a mut ScriptScopes,
    pub(crate) proven: &'a FxHashSet<String>,
    pub(crate) proc_vars: &'a FxHashSet<String>,
}
pub(crate) struct BuildContext<'a> {
    pub(crate) parsed: &'a ParsedFile,
    pub(crate) bindings: &'a FxHashMap<String, String>,
    pub(crate) table: &'a mut ScopeTable,
}
pub(crate) struct ScriptSources<'a> {
    pub(crate) bindings: &'a FxHashMap<String, String>,
    pub(crate) namespaces: &'a FxHashSet<String>,
    pub(crate) cjs: &'a CjsSourceTable,
    pub(crate) declared_by_scope: &'a ScopeNames,
}
fn is_visible_in_scope(variable: &str, timeline: &ScopeTimeline, shadowed: &[&FxHashSet<String>]) -> bool {
    timeline.declared.contains(variable) && !shadowed.iter().any(|inner| inner.contains(variable))
}

fn collect_timeline_state(
    byte: usize,
    timeline: &ScopeTimeline,
    shadowed: &[&FxHashSet<String>],
    levels: &mut FxHashMap<String, i32>,
    proc_vars: &mut FxHashSet<String>,
) {
    for (variable, entries) in &timeline.events {
        if levels.contains_key(variable) || !is_visible_in_scope(variable, timeline, shadowed) {
            continue;
        }
        let level = latest_entry_before(entries, byte, ENV_NONE);
        if level > ENV_NONE {
            levels.insert(variable.clone(), level);
        }
    }
    for (variable, entries) in &timeline.procs {
        if !proc_vars.contains(variable)
            && is_visible_in_scope(variable, timeline, shadowed)
            && latest_entry_before(entries, byte, false)
        {
            proc_vars.insert(variable.clone());
        }
    }
}

pub(crate) fn script_state_at(node: Node<'_>, table: &ScopeTable) -> EnvState {
    let mut levels: FxHashMap<String, i32> = FxHashMap::default();
    let mut proc_vars: FxHashSet<String> = FxHashSet::default();
    let mut shadowed: Vec<&FxHashSet<String>> = Vec::new();
    let byte = node.start_byte();
    for timeline in ancestors(node).filter_map(|scope| table.get(&scope.id())) {
        if !timeline.events.is_empty() || !timeline.procs.is_empty() {
            collect_timeline_state(byte, timeline, &shadowed, &mut levels, &mut proc_vars);
        }
        if !timeline.declared.is_empty() {
            shadowed.push(&timeline.declared);
        }
    }
    let active: FxHashSet<String> = levels.keys().cloned().collect();
    let proven: FxHashSet<String> = levels
        .iter()
        .filter(|(_, level)| **level == ENV_PROVEN)
        .map(|(variable, _)| variable.clone())
        .collect();
    (active, proven, proc_vars)
}

pub(crate) fn script_state_if_any(node: Node<'_>, table: &ScopeTable, has_state: bool) -> EnvState {
    if !has_state {
        return EnvState::default();
    }
    script_state_at(node, table)
}

pub(crate) fn static_captures<'h>(
    pattern: &'static LazyLock<Option<Regex>>,
    text: &'h str,
) -> Option<regex::Captures<'h>> {
    pattern.as_ref()?.captures(text)
}
