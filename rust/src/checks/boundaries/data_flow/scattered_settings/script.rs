//! SAFE-1 script env-read analysis: scopes, process env provenance,
//! destructuring, forwarding, and read detection.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use super::branches::{
    js_body_terminates, js_branch_info, js_branch_node, js_can_cap_branch, js_closure_can_cap, js_finally_has_jump,
    js_try_skips, script_event_order,
};
use super::rules::{
    SCRIPT_ENV_PARAM_NAMES, is_command_runner_callee, is_script_app_setting, is_settings_file,
    is_settings_module_target, is_subprocess_callee,
};
use super::timeline::{
    ExpiryRange, SkipRanges, TimelineEntry, branch_ends_cleared, cap_branch_entries, latest_entry_before,
};
use crate::checks::boundaries::data_flow::common::{
    first_non_comment_child, non_comment_children, script_string_literal,
};
use crate::clients::script_calls::{ScriptScopes, VAR_SCOPES, bound_names, script_bindings};

use crate::syntax::python_scopes::ancestors;
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of, named_children, node_text};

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

const UNWRAP_EXPR_KINDS: &[&str] = &[
    "parenthesized_expression",
    "non_null_expression",
    "as_expression",
    "satisfies_expression",
];
const PROCESS_TARGETS: &[&str] = &["process", "node:process", "process/default", "node:process/default"];
const PROCESS_ENV_IMPORT_TARGETS: &[&str] = &["process/env", "node:process/env"];
const PROCESS_REQUIRE_SOURCES: &[&str] = &["process", "node:process"];
const GLOBAL_OWNERS: &[&str] = &["globalThis", "global"];
const OBJECT_WRAP_CALLS: &[&str] = &["Object.assign", "Object.freeze", "Object.seal", "structuredClone"];
const FALLBACK_OPERATORS: &[&str] = &["??", "||"];
const SCRIPT_NON_MAPPING_LITERALS: &[&str] = &["string", "template_string", "number", "true", "false", "array"];
const LOGICAL_ASSIGN_OPS: &[&str] = &["??=", "||="];
const OBJECT_ASSIGN_MIN_ARGS: usize = 2;
const SAFE_OBJECT_CALLS: &[&str] = &[
    "Array.isArray",
    "Boolean",
    "Object.assign",
    "Object.defineProperties",
    "Object.defineProperty",
    "Object.keys",
    "Object.values",
    "Object.entries",
    "Object.freeze",
    "Object.seal",
    "Object.is",
    "Object.hasOwn",
    "Object.getOwnPropertyNames",
    "Object.getPrototypeOf",
    "Object.prototype.hasOwnProperty.call",
    "Reflect.deleteProperty",
    "Reflect.ownKeys",
    "Reflect.set",
    "structuredClone",
];
const PROCESS_ENV_TYPES: &[&str] = &["NodeJS.ProcessEnv", "ProcessEnv"];
const STRING_VAL_TOKENS: &[&str] = &["string", "undefined", "null"];
const NULLISH_TYPES: &[&str] = &["undefined", "null"];
const SCRIPT_ASSIGN_KINDS: &[&str] = &["assignment_expression", "augmented_assignment_expression"];
const WRITE_PATTERN_KINDS: &[&str] = &[
    "pair_pattern",
    "object_pattern",
    "array_pattern",
    "assignment_pattern",
    "rest_pattern",
    "parenthesized_expression",
];
const INFERRED_CALLBACK_METHODS: &[&str] = &[
    "refine",
    "superRefine",
    "transform",
    "check",
    "then",
    "catch",
    "from",
    "groupBy",
    "on",
    "once",
    "subscribe",
    "map",
    "filter",
    "find",
    "findIndex",
    "findLast",
    "findLastIndex",
    "some",
    "every",
    "forEach",
    "flatMap",
    "reduce",
    "reduceRight",
    "sort",
    "toSorted",
];
const MAP_LOOKUP_METHODS: &[&str] = &["get", "has"];
const AMBIENT_DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
const HANDLER_KINDS: &[&str] = &[
    "variable_declarator",
    "assignment_expression",
    "augmented_assignment_expression",
    "call_expression",
    "for_in_statement",
];

static RECORD_WRAPPER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:Partial|Readonly|Required)<(.+)>$").expect("valid record wrapper regex"));
static RECORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:Record|Map|ReadonlyMap)<string,(.+)>$").expect("valid record regex"));
static INDEX_SIG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\{(?:readonly)?\[[^:\]]+:string\]:([^;}]+);?\}$").expect("valid index signature regex")
});

pub type ScopeEvents = HashMap<String, Vec<TimelineEntry<i32>>>;
pub type ProcEvents = HashMap<String, Vec<TimelineEntry<bool>>>;

#[derive(Default, Clone)]
pub struct ScopeTimeline {
    pub events: ScopeEvents,
    pub procs: ProcEvents,
    pub declared: HashSet<String>,
}

pub type ScopeTable = HashMap<usize, ScopeTimeline>;
pub type CjsSourceTable = HashMap<usize, HashMap<String, (String, bool)>>;
pub type EnvState = (HashSet<String>, HashSet<String>, HashSet<String>);

fn normalized_callee(parsed: &ParsedFile, node: Option<Node<'_>>) -> String {
    parsed
        .text_of(node)
        .unwrap_or("")
        .split_whitespace()
        .collect::<String>()
        .replace("?.", ".")
}

fn member_or_index_name<'tree>(parsed: &ParsedFile, node: Node<'tree>) -> (Option<Node<'tree>>, Option<String>) {
    if node.kind() == "member_expression" {
        return (
            node.child_by_field_name("object"),
            parsed.text_of(node.child_by_field_name("property")).map(str::to_string),
        );
    }
    if node.kind() == "subscript_expression" {
        return (
            node.child_by_field_name("object"),
            script_string_literal(parsed, node.child_by_field_name("index")),
        );
    }
    (None, None)
}

fn is_require_process_call(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    require_module_literal(parsed, node).is_some_and(|source| PROCESS_REQUIRE_SOURCES.contains(&source.as_str()))
}

fn is_global_process(parsed: &ParsedFile, inner: Node<'_>, scopes: &mut ScriptScopes) -> bool {
    let (object, key) = member_or_index_name(parsed, inner);
    if key.as_deref() != Some("process") {
        return false;
    }
    let Some(owner) = object.and_then(|object| unwrap_script_expr(Some(object))) else {
        return false;
    };
    let owner_name = parsed.node_text(owner);
    GLOBAL_OWNERS.contains(&owner_name) && !scopes.is_shadowed(parsed, owner, owner_name, false)
}

fn real_process_node(
    parsed: &ParsedFile,
    node: Option<Node<'_>>,
    bindings: &HashMap<String, String>,
    scopes: &mut ScriptScopes,
    proc_vars: &HashSet<String>,
) -> bool {
    let mut inner = unwrap_script_expr(node);
    while let Some(current) = inner.filter(|current| current.kind() == "assignment_expression") {
        inner = unwrap_script_expr(current.child_by_field_name("right"));
    }
    let Some(inner) = inner else {
        return false;
    };
    if is_require_process_call(parsed, Some(inner)) || is_global_process(parsed, inner, scopes) {
        return true;
    }
    if inner.kind() != "identifier" {
        return false;
    }
    let name = parsed.node_text(inner);
    if proc_vars.contains(name) {
        return true;
    }
    if scopes.is_shadowed(parsed, inner, name, false) {
        return false;
    }
    match bindings.get(name) {
        Some(target) => PROCESS_TARGETS.contains(&target.as_str()),
        None => name == "process",
    }
}

fn real_process_env(
    parsed: &ParsedFile,
    node: Option<Node<'_>>,
    bindings: &HashMap<String, String>,
    scopes: &mut ScriptScopes,
    proc_vars: &HashSet<String>,
) -> bool {
    let Some(inner) = unwrap_script_expr(node) else {
        return false;
    };
    if matches!(inner.kind(), "identifier" | "shorthand_property_identifier") {
        let name = parsed.node_text(inner);
        return bindings
            .get(name)
            .is_some_and(|target| PROCESS_ENV_IMPORT_TARGETS.contains(&target.as_str()))
            && !scopes.is_shadowed(parsed, inner, name, false);
    }
    let (object, key) = member_or_index_name(parsed, inner);
    key.as_deref() == Some("env") && real_process_node(parsed, object, bindings, scopes, proc_vars)
}

fn call_composite_children<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> Vec<Node<'tree>> {
    let callee = normalized_callee(parsed, call.child_by_field_name("function"));
    let Some(args) = call.child_by_field_name("arguments") else {
        return Vec::new();
    };
    if OBJECT_WRAP_CALLS.contains(&callee.as_str()) {
        return non_comment_children(args);
    }
    if callee == "Object.fromEntries" {
        if let Some(first) = first_non_comment_child(args) {
            return vec![unwrap_entries_call(parsed, first)];
        }
    }
    Vec::new()
}

fn unwrap_entries_call<'tree>(parsed: &ParsedFile, node: Node<'tree>) -> Node<'tree> {
    let Some(inner) = unwrap_script_expr(Some(node)) else {
        return node;
    };
    if inner.kind() != "call_expression"
        || normalized_callee(parsed, inner.child_by_field_name("function")) != "Object.entries"
    {
        return node;
    }
    let args = inner.child_by_field_name("arguments");
    args.and_then(|args| first_non_comment_child(args)).unwrap_or(node)
}

fn script_composite_children<'tree>(parsed: &ParsedFile, inner: Node<'tree>) -> Vec<Node<'tree>> {
    if inner.kind() == "object" {
        return named_children(inner)
            .into_iter()
            .filter(|child| child.kind() == "spread_element")
            .filter_map(first_non_comment_child)
            .collect();
    }
    if inner.kind() == "assignment_expression" {
        return inner.child_by_field_name("right").into_iter().collect();
    }
    if inner.kind() == "call_expression" {
        return call_composite_children(parsed, inner);
    }
    if inner.kind() == "binary_expression" {
        let operator = parsed.text_of(inner.child_by_field_name("operator")).unwrap_or("");
        if FALLBACK_OPERATORS.contains(&operator) || operator == "&&" {
            let mut children: Vec<Node<'tree>> = inner.child_by_field_name("right").into_iter().collect();
            if FALLBACK_OPERATORS.contains(&operator) {
                children.extend(inner.child_by_field_name("left"));
            }
            return children;
        }
    }
    if inner.kind() == "ternary_expression" {
        return [
            inner.child_by_field_name("consequence"),
            inner.child_by_field_name("alternative"),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    Vec::new()
}

fn is_env_value_expr(
    parsed: &ParsedFile,
    node: Option<Node<'_>>,
    bindings: &HashMap<String, String>,
    scopes: &mut ScriptScopes,
    active: &HashSet<String>,
    proc_vars: &HashSet<String>,
) -> bool {
    let Some(inner) = unwrap_script_expr(node) else {
        return false;
    };
    if real_process_env(parsed, Some(inner), bindings, scopes, proc_vars) {
        return true;
    }
    if matches!(inner.kind(), "identifier" | "shorthand_property_identifier")
        && active.contains(parsed.node_text(inner))
    {
        return true;
    }
    script_composite_children(parsed, inner)
        .into_iter()
        .any(|child| is_env_value_expr(parsed, Some(child), bindings, scopes, active, proc_vars))
}

fn env_expr_level(
    parsed: &ParsedFile,
    value: Option<Node<'_>>,
    bindings: &HashMap<String, String>,
    scopes: &mut ScriptScopes,
    active: &HashSet<String>,
    proven: &HashSet<String>,
    proc_vars: &HashSet<String>,
) -> i32 {
    if is_env_value_expr(parsed, value, bindings, scopes, proven, proc_vars) {
        return ENV_PROVEN;
    }
    if is_env_value_expr(parsed, value, bindings, scopes, active, proc_vars) {
        return ENV_INFERRED;
    }
    ENV_NONE
}

fn script_param_env_level(
    parsed: &ParsedFile,
    name: &str,
    annotation: Option<&str>,
    default: Option<Node<'_>>,
    bindings: &HashMap<String, String>,
    scopes: &mut ScriptScopes,
    proven: &HashSet<String>,
    proc_vars: &HashSet<String>,
) -> i32 {
    if is_env_value_expr(parsed, default, bindings, scopes, proven, proc_vars)
        || annotation.is_some_and(is_process_env_type)
    {
        return ENV_PROVEN;
    }
    if SCRIPT_ENV_PARAM_NAMES.contains(&name) {
        let inner_default = unwrap_script_expr(default);
        if annotation.is_none()
            && inner_default.is_some_and(|default| SCRIPT_NON_MAPPING_LITERALS.contains(&default.kind()))
        {
            return ENV_NONE;
        }
        if annotation.is_none() || annotation.is_some_and(is_js_env_annotation) {
            return ENV_INFERRED;
        }
        return ENV_NONE;
    }
    ENV_NONE
}

fn delta_depth(text: &str, index: usize, ch: char) -> i32 {
    if matches!(ch, '<' | '{' | '[' | '(') {
        return 1;
    }
    if matches!(ch, '>' | '}' | ']' | ')') && !(ch == '>' && index > 0 && text.as_bytes()[index - 1] == b'=') {
        return -1;
    }
    0
}

fn ts_has_matching_outer_parens(text: &str) -> bool {
    if text.len() < 2 || !text.starts_with('(') || !text.ends_with(')') {
        return false;
    }
    let mut depth = 0i32;
    for (index, ch) in text[..text.len() - 1].char_indices() {
        depth += delta_depth(text, index, ch);
        if depth <= 0 {
            return false;
        }
    }
    depth == 1
}

fn ts_unparen(mut text: &str) -> &str {
    while ts_has_matching_outer_parens(text) {
        text = &text[1..text.len() - 1];
    }
    text
}

fn strip_nullish_union(text: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    for (index, ch) in text.char_indices() {
        depth += delta_depth(text, index, ch);
        if ch == '|' && depth == 0 {
            parts.push(&text[start..index]);
            start = index + 1;
        }
    }
    parts.push(&text[start..]);
    let non_null: Vec<&str> = parts
        .into_iter()
        .filter(|part| !part.is_empty() && !NULLISH_TYPES.contains(&ts_unparen(part)))
        .collect();
    if non_null.len() == 1 {
        non_null[0].to_string()
    } else {
        text.to_string()
    }
}

fn unwrap_ts_type(raw: &str) -> String {
    let mut compact: String = raw.trim_start_matches(':').split_whitespace().collect();
    loop {
        let mut unwrapped = strip_nullish_union(ts_unparen(&compact));
        if let Some(captures) = RECORD_WRAPPER_RE.captures(&unwrapped) {
            unwrapped = captures
                .get(1)
                .map(|found| found.as_str().to_string())
                .unwrap_or_default();
        }
        if unwrapped == compact {
            return compact;
        }
        compact = unwrapped;
    }
}

fn is_string_union(text: &str) -> bool {
    let parts: Vec<&str> = ts_unparen(text)
        .split('|')
        .filter(|part| !part.is_empty())
        .map(ts_unparen)
        .collect();
    !parts.is_empty() && parts.contains(&"string") && parts.iter().all(|part| STRING_VAL_TOKENS.contains(part))
}

fn is_process_env_type(raw: &str) -> bool {
    PROCESS_ENV_TYPES.contains(&unwrap_ts_type(raw).as_str())
}

fn is_js_env_annotation(raw: &str) -> bool {
    let compact = unwrap_ts_type(raw);
    if PROCESS_ENV_TYPES.contains(&compact.as_str()) {
        return true;
    }
    if let Some(captures) = RECORD_RE.captures(&compact) {
        return captures.get(1).is_some_and(|inner| is_string_union(inner.as_str()));
    }
    if let Some(captures) = INDEX_SIG_RE.captures(&compact) {
        return captures.get(1).is_some_and(|inner| is_string_union(inner.as_str()));
    }
    false
}

fn is_inferred_callback(parsed: &ParsedFile, function: Node<'_>) -> bool {
    let Some(args) = function.parent().filter(|parent| parent.kind() == "arguments") else {
        return false;
    };
    let Some(call) = args.parent().filter(|parent| parent.kind() == "call_expression") else {
        return false;
    };
    let Some(callee) = call
        .child_by_field_name("function")
        .filter(|callee| callee.kind() == "member_expression")
    else {
        return false;
    };
    INFERRED_CALLBACK_METHODS.contains(&parsed.text_of(callee.child_by_field_name("property")).unwrap_or(""))
}

fn is_script_write(node: Node<'_>) -> bool {
    let mut unwrapped = node;
    loop {
        let Some(parent) = unwrapped.parent() else {
            return false;
        };
        if parent.kind() == "parenthesized_expression" {
            unwrapped = parent;
            continue;
        }
        if parent.kind() == "update_expression"
            || (parent.kind() == "unary_expression" && parsed_operator_is_delete(parent, unwrapped))
        {
            return true;
        }
        break;
    }
    let mut current = node;
    loop {
        let Some(ancestor) = current.parent() else {
            return false;
        };
        if !WRITE_PATTERN_KINDS.contains(&ancestor.kind()) {
            return SCRIPT_ASSIGN_KINDS.contains(&ancestor.kind())
                && ancestor.child_by_field_name("left") == Some(current);
        }
        if ancestor.kind() == "assignment_pattern" && ancestor.child_by_field_name("left") != Some(current) {
            return false;
        }
        current = ancestor;
    }
}

fn parsed_operator_is_delete(parent: Node<'_>, _node: Node<'_>) -> bool {
    parent
        .child_by_field_name("operator")
        .is_some_and(|operator| operator.kind() == "delete")
}

fn is_method_callee(node: Node<'_>) -> bool {
    node.kind() == "member_expression"
        && node.parent().is_some_and(|parent| {
            parent.kind() == "call_expression" && parent.child_by_field_name("function") == Some(node)
        })
}

fn is_in_type_query(node: Node<'_>) -> bool {
    ancestors(node)
        .into_iter()
        .any(|ancestor| ancestor.kind() == "type_query")
}

fn member_or_subscript_key<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
    constants: Option<&HashMap<String, String>>,
    is_shadowed_key: bool,
) -> Option<(Node<'tree>, String)> {
    if is_script_write(node) || is_method_callee(node) || is_in_type_query(node) {
        return None;
    }
    let object = unwrap_script_expr(node.child_by_field_name("object"))?;
    let key = node
        .child_by_field_name("property")
        .or_else(|| node.child_by_field_name("index"));
    let name = if node.kind() == "member_expression" {
        key.map(|key| node_text(&parsed.text, key)).unwrap_or("").to_string()
    } else {
        let unwrapped = key.and_then(|key| unwrap_script_expr(Some(key)));
        let mut name = script_string_literal(parsed, unwrapped);
        if name.is_none() && !is_shadowed_key {
            if let (Some(constants), Some(unwrapped)) =
                (constants, unwrapped.filter(|node| node.kind() == "identifier"))
            {
                name = constants.get(parsed.node_text(unwrapped)).cloned();
            }
        }
        name?
    };
    Some((object, name))
}

fn unwrap_script_expr<'a>(mut node: Option<Node<'a>>) -> Option<Node<'a>> {
    while let Some(current) = node {
        if UNWRAP_EXPR_KINDS.contains(&current.kind()) {
            node = first_non_comment_child(current);
        } else {
            return Some(current);
        }
    }
    None
}

fn script_string_or_none(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    script_string_literal(parsed, node)
}

fn property_key_name(parsed: &ParsedFile, key: Option<Node<'_>>) -> Option<String> {
    let key = key?;
    if key.kind() == "computed_property_name" {
        return script_string_or_none(parsed, first_non_comment_child(key));
    }
    if key.kind() == "string" {
        script_string_or_none(parsed, Some(key))
    } else {
        parsed.text_of(Some(key)).map(str::to_string)
    }
}

fn import_require_bindings(parsed: &ParsedFile) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for clause in parsed.nodes_of(&["import_require_clause"]) {
        let parts = non_comment_children(clause);
        if parts.len() < 2 {
            continue;
        }
        let name = parsed.text_of(Some(parts[0])).unwrap_or("").to_string();
        let source = script_string_or_none(parsed, Some(parts[1]));
        if !name.is_empty() {
            if let Some(source) = source {
                out.insert(name, source);
            }
        }
    }
    out
}

fn require_module_literal(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let inner = unwrap_script_expr(node)?;
    if inner.kind() != "call_expression" || parsed.text_of(inner.child_by_field_name("function")) != Some("require") {
        return None;
    }
    let args = inner.child_by_field_name("arguments")?;
    script_string_or_none(parsed, first_non_comment_child(args))
}

fn require_source(parsed: &ParsedFile, declaration: Node<'_>) -> Option<(String, Option<String>)> {
    let value = unwrap_script_expr(declaration.child_by_field_name("value"))?;
    if let Some(source) = require_module_literal(parsed, Some(value)) {
        return Some((source, None));
    }
    if !matches!(value.kind(), "member_expression" | "subscript_expression") {
        return None;
    }
    let source = require_module_literal(parsed, value.child_by_field_name("object"))?;
    let property = if value.kind() == "member_expression" {
        parsed
            .text_of(value.child_by_field_name("property"))
            .map(str::to_string)
    } else {
        script_string_or_none(
            parsed,
            value
                .child_by_field_name("index")
                .and_then(|index| unwrap_script_expr(Some(index))),
        )
    };
    property
        .filter(|property| !property.is_empty())
        .map(|property| (source, Some(property)))
}

fn namespace_import_names(parsed: &ParsedFile) -> HashSet<String> {
    let mut names = HashSet::new();
    for statement in parsed.nodes_of(&["import_statement"]) {
        for clause in named_children(statement) {
            if clause.kind() != "import_clause" {
                continue;
            }
            for namespace in named_children(clause) {
                if namespace.kind() == "namespace_import" {
                    if let Some(identifier) = first_non_comment_child(namespace) {
                        names.insert(parsed.node_text(identifier).to_string());
                    }
                }
            }
        }
    }
    names
}

fn decl_owner(node: Node<'_>, is_var: bool) -> Option<Node<'_>> {
    let targets: &[&str] = if is_var { VAR_SCOPES } else { DECLARING_SCOPES };
    ancestors(node)
        .into_iter()
        .find(|scope| targets.contains(&scope.kind()))
}

fn namespace_and_cjs_sources(parsed: &ParsedFile) -> (HashSet<String>, CjsSourceTable) {
    let namespaces = namespace_import_names(parsed);
    let mut cjs: CjsSourceTable = HashMap::new();
    for (name, source) in import_require_bindings(parsed) {
        cjs.entry(parsed.root().id()).or_default().insert(name, (source, true));
    }
    for declaration in parsed.nodes_of(&["variable_declarator"]) {
        let Some((source, property)) = require_source(parsed, declaration) else {
            continue;
        };
        let is_var = declaration
            .parent()
            .is_some_and(|parent| parent.kind() == "variable_declaration");
        let Some(owner) = decl_owner(declaration, is_var) else {
            continue;
        };
        let left = declaration.child_by_field_name("name");
        let is_namespace = property.is_none() && left.is_some_and(|left| left.kind() == "identifier");
        let base = property
            .as_ref()
            .map_or_else(|| source.clone(), |property| format!("{source}/{property}"));
        let bucket = cjs.entry(owner.id()).or_default();
        for name in bound_names(parsed, left) {
            let target = if is_namespace || (property.is_some() && left.is_some_and(|left| left.kind() == "identifier"))
            {
                base.clone()
            } else {
                format!("{base}/{name}")
            };
            bucket.insert(name, (target, is_namespace));
        }
    }
    (namespaces, cjs)
}

fn resolved_callee_source(
    parsed: &ParsedFile,
    call: Node<'_>,
    head: &str,
    bindings: &HashMap<String, String>,
    namespaces: &HashSet<String>,
    cjs: &CjsSourceTable,
    scopes: &mut ScriptScopes,
    declared_by_scope: &HashMap<usize, HashSet<String>>,
) -> (Option<String>, bool) {
    for scope in ancestors(call) {
        if !DECLARING_SCOPES.contains(&scope.kind()) {
            continue;
        }
        if let Some(entry) = cjs.get(&scope.id()).and_then(|bucket| bucket.get(head)) {
            return (Some(entry.0.clone()), entry.1);
        }
        if scope.kind() != "program"
            && declared_by_scope
                .get(&scope.id())
                .is_some_and(|declared| declared.contains(head))
        {
            return (None, false);
        }
    }
    if scopes.is_shadowed(parsed, call, head, false) {
        return (None, false);
    }
    (bindings.get(head).cloned(), namespaces.contains(head))
}

fn object_assign_target_and_sources<'tree>(
    parsed: &ParsedFile,
    call: Node<'tree>,
) -> (Option<String>, Vec<Node<'tree>>) {
    if normalized_callee(parsed, call.child_by_field_name("function")) != "Object.assign" {
        return (None, Vec::new());
    }
    let Some(args) = call.child_by_field_name("arguments") else {
        return (None, Vec::new());
    };
    let items = non_comment_children(args);
    if items.len() < OBJECT_ASSIGN_MIN_ARGS {
        return (None, Vec::new());
    }
    let mut target = unwrap_script_expr(Some(items[0]));
    if let Some(inner) = target.filter(|target| SCRIPT_ASSIGN_KINDS.contains(&target.kind())) {
        target = unwrap_script_expr(inner.child_by_field_name("left"));
    }
    let Some(target) = target.filter(|target| target.kind() == "identifier") else {
        return (None, Vec::new());
    };
    let sources: Vec<Node<'tree>> = items[1..]
        .iter()
        .filter_map(|source| {
            if source.kind() == "spread_element" {
                first_non_comment_child(*source)
            } else {
                Some(*source)
            }
        })
        .collect();
    (Some(parsed.node_text(target).to_string()), sources)
}

fn owner_scope(node: Node<'_>, is_var: bool) -> Option<Node<'_>> {
    let targets: &[&str] = if is_var { VAR_SCOPES } else { DECLARING_SCOPES };
    ancestors(node)
        .into_iter()
        .find(|scope| targets.contains(&scope.kind()))
}

fn branch_clears_or_terminates<T: Copy + PartialEq>(
    entries: &[TimelineEntry<T>],
    branch: Option<Node<'_>>,
    cleared: T,
) -> bool {
    let Some(branch) = branch else {
        return false;
    };
    js_body_terminates(Some(branch)) || branch_ends_cleared(entries, branch.start_byte(), branch.end_byte(), cleared)
}

fn exhaustive_if_parent<'tree, T: Copy + PartialEq>(
    ancestor: Node<'tree>,
    branch: Node<'tree>,
    entries: &[TimelineEntry<T>],
    cleared: T,
) -> Option<(Node<'tree>, SkipRanges)> {
    if ancestor.kind() == "if_statement" {
        let alternative = ancestor.child_by_field_name("alternative");
        return alternative
            .filter(|alternative| js_body_terminates(Some(*alternative)))
            .map(|_| (ancestor, vec![(branch.end_byte(), ancestor.end_byte())]));
    }
    let parent = ancestor.parent()?;
    if parent.kind() != "if_statement" {
        return None;
    }
    let consequence = parent.child_by_field_name("consequence");
    branch_clears_or_terminates(entries, consequence, cleared).then_some((parent, Vec::new()))
}

fn exhaustive_parent<'tree, T: Copy + PartialEq>(
    ancestor: Node<'tree>,
    branch: Node<'tree>,
    entries: &[TimelineEntry<T>],
    cleared: T,
) -> Option<(Node<'tree>, SkipRanges)> {
    if matches!(ancestor.kind(), "if_statement" | "else_clause") {
        return exhaustive_if_parent(ancestor, branch, entries, cleared);
    }
    if ancestor.kind() == "try_statement" {
        let handler = ancestor.child_by_field_name("handler");
        let ok = !js_finally_has_jump(ancestor)
            && handler.is_none_or(|handler| js_body_terminates(handler.child_by_field_name("body")));
        return ok.then(|| (ancestor, js_try_skips(ancestor, true)));
    }
    if ancestor.kind() == "catch_clause" {
        let parent = ancestor.parent()?;
        if parent.kind() != "try_statement" {
            return None;
        }
        let try_body = parent.child_by_field_name("body");
        let ok = !js_finally_has_jump(parent) && branch_clears_or_terminates(entries, try_body, cleared);
        return ok.then(|| (parent, js_try_skips(parent, false)));
    }
    None
}

fn clear_expiry_and_cap<T: Copy + PartialEq>(
    node: Node<'_>,
    owner: Node<'_>,
    entries: &[TimelineEntry<T>],
    cleared: T,
) -> (ExpiryRange, SkipRanges, ExpiryRange) {
    let mut current = node;
    let mut cap_range: ExpiryRange = None;
    let mut skips: Vec<(usize, usize)> = Vec::new();
    for ancestor in ancestors(node) {
        if ancestor == owner {
            return (None, skips, cap_range);
        }
        if VAR_SCOPES.contains(&ancestor.kind()) {
            let closure = (ancestor.start_byte(), ancestor.end_byte());
            return (
                Some(closure),
                skips,
                if js_closure_can_cap(node, ancestor) {
                    Some(closure)
                } else {
                    None
                },
            );
        }
        let Some(branch) = js_branch_node(ancestor, current.start_byte()) else {
            continue;
        };
        let branch_range = (branch.start_byte(), branch.end_byte());
        if js_can_cap_branch(ancestor, branch, node.start_byte(), owner) {
            cap_range = Some(branch_range);
        }
        if let Some((promoted, extra_skips)) = exhaustive_parent(ancestor, branch, entries, cleared) {
            current = promoted;
            skips.extend(extra_skips);
            continue;
        }
        return (Some(branch_range), skips, cap_range);
    }
    (None, skips, cap_range)
}

fn entry_for(
    track: &mut ScopeEvents,
    node: Node<'_>,
    owner: Node<'_>,
    name: &str,
    cleared: i32,
) -> (ExpiryRange, SkipRanges) {
    let entries = track.get(name).cloned().unwrap_or_default();
    let (expiry, skips, cap) = clear_expiry_and_cap(node, owner, &entries, cleared);
    if let Some(existing) = track.get(name).cloned() {
        track.insert(name.to_string(), cap_branch_entries(&existing, cap, node.end_byte()));
    }
    (expiry, skips)
}

impl ScopeTimeline {
    fn record(&mut self, node: Node<'_>, owner: Node<'_>, name: &str, start: usize, level: i32, is_proc: bool) {
        let branch_meta = js_branch_info(node, owner);
        let (level_expiry, level_skips) = if level == ENV_NONE {
            entry_for(&mut self.events, node, owner, name, ENV_NONE)
        } else {
            branch_meta.clone()
        };
        let (proc_expiry, proc_skips) = if is_proc {
            branch_meta
        } else {
            let current = self.procs.get(name).cloned().unwrap_or_default();
            let (expiry, skips, cap) = clear_expiry_and_cap(node, owner, &current, false);
            if let Some(existing) = self.procs.get(name).cloned() {
                self.procs
                    .insert(name.to_string(), cap_branch_entries(&existing, cap, node.end_byte()));
            }
            (expiry, skips)
        };
        self.events
            .entry(name.to_string())
            .or_default()
            .push((start, level_expiry, level_skips, level));
        self.procs
            .entry(name.to_string())
            .or_default()
            .push((start, proc_expiry, proc_skips, is_proc));
    }
}

fn declaring_scope<'tree, 'a>(
    node: Node<'tree>,
    name: &str,
    table: &'a ScopeTable,
) -> Option<(Node<'tree>, &'a ScopeTimeline)> {
    for scope in ancestors(node) {
        if !DECLARING_SCOPES.contains(&scope.kind()) {
            continue;
        }
        if let Some(timeline) = table.get(&scope.id()) {
            if timeline.declared.contains(name) {
                return Some((scope, timeline));
            }
        }
    }
    None
}

fn record_loop_scoped_clear(node: Node<'_>, name: &str, table: &mut ScopeTable, start_byte: usize, body: Node<'_>) {
    let Some((scope, _)) = declaring_scope(node, name, table) else {
        return;
    };
    let id = scope.id();
    let Some(timeline) = table.get_mut(&id) else {
        return;
    };
    let expiry = Some((body.start_byte(), body.end_byte()));
    timeline
        .events
        .entry(name.to_string())
        .or_default()
        .push((start_byte, expiry, Vec::new(), ENV_NONE));
    timeline
        .procs
        .entry(name.to_string())
        .or_default()
        .push((start_byte, expiry, Vec::new(), false));
}

fn append_to_declaring_scope(
    node: Node<'_>,
    name: &str,
    table: &mut ScopeTable,
    start_byte: usize,
    level: i32,
    is_proc: bool,
) {
    let Some((scope, _)) = declaring_scope(node, name, table) else {
        return;
    };
    let id = scope.id();
    if let Some(timeline) = table.get_mut(&id) {
        timeline.record(node, scope, name, start_byte, level, is_proc);
    }
}

fn has_any_env_vars(table: &ScopeTable) -> bool {
    table.values().any(|timeline| {
        timeline
            .events
            .values()
            .any(|entries| entries.iter().any(|(_, _, _, level)| *level > ENV_NONE))
            || timeline
                .procs
                .values()
                .any(|entries| entries.iter().any(|(_, _, _, is_proc)| *is_proc))
    })
}

fn is_script_locally_shadowed(node: Node<'_>, name: &str, table: &ScopeTable) -> bool {
    ancestors(node).into_iter().any(|scope| {
        DECLARING_SCOPES.contains(&scope.kind())
            && scope.kind() != "program"
            && table
                .get(&scope.id())
                .is_some_and(|timeline| timeline.declared.contains(name))
    })
}

fn merge_state(
    node: Node<'_>,
    timeline: &ScopeTimeline,
    levels: &mut HashMap<String, i32>,
    proc_vars: &mut HashSet<String>,
    seen: &mut HashSet<String>,
) {
    let mut declared: Vec<&String> = timeline.declared.iter().collect();
    declared.sort();
    for variable in declared {
        if seen.contains(variable) {
            continue;
        }
        seen.insert(variable.clone());
        if let Some(entries) = timeline.events.get(variable) {
            let level = latest_entry_before(entries, node.start_byte(), ENV_NONE);
            if level > ENV_NONE {
                levels.insert(variable.clone(), level);
            }
        }
        if let Some(entries) = timeline.procs.get(variable) {
            if latest_entry_before(entries, node.start_byte(), false) {
                proc_vars.insert(variable.clone());
            }
        }
    }
}

fn script_state_at(node: Node<'_>, table: &ScopeTable) -> EnvState {
    let mut levels: HashMap<String, i32> = HashMap::new();
    let mut proc_vars: HashSet<String> = HashSet::new();
    let mut seen: HashSet<String> = HashSet::new();
    for scope in ancestors(node) {
        if !DECLARING_SCOPES.contains(&scope.kind()) {
            continue;
        }
        if let Some(timeline) = table.get(&scope.id()) {
            merge_state(node, timeline, &mut levels, &mut proc_vars, &mut seen);
        }
    }
    let active: HashSet<String> = levels.keys().cloned().collect();
    let proven: HashSet<String> = levels
        .iter()
        .filter(|(_, level)| **level == ENV_PROVEN)
        .map(|(variable, _)| variable.clone())
        .collect();
    (active, proven, proc_vars)
}

struct BuildContext<'a> {
    parsed: &'a ParsedFile,
    bindings: &'a HashMap<String, String>,
    table: &'a mut ScopeTable,
}

fn object_pattern_target(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    scopes: &mut ScriptScopes,
    left: Node<'_>,
    value: Option<Node<'_>>,
    state: &EnvState,
) -> (Option<String>, i32) {
    let (active, proven, proc_vars) = state;
    if real_process_node(parsed, value, bindings, scopes, proc_vars) {
        return (destructured_env_alias(parsed, left), ENV_PROVEN);
    }
    let level = env_expr_level(parsed, value, bindings, scopes, active, proven, proc_vars);
    if level > ENV_NONE {
        return (destructured_rest_alias(parsed, left), level);
    }
    (None, ENV_NONE)
}

fn record_pattern_assignment(
    ctx: &mut BuildContext<'_>,
    scopes: &mut ScriptScopes,
    node: Node<'_>,
    left: Node<'_>,
    right: Option<Node<'_>>,
    state: &EnvState,
) {
    let (alias, level) = if left.kind() == "object_pattern" {
        object_pattern_target(ctx.parsed, ctx.bindings, scopes, left, right, state)
    } else {
        (None, ENV_NONE)
    };
    for bound in bound_names(ctx.parsed, Some(left)) {
        append_to_declaring_scope(
            node,
            &bound,
            ctx.table,
            node.end_byte(),
            if Some(&bound) == alias.as_ref() {
                level
            } else {
                ENV_NONE
            },
            false,
        );
    }
}

fn record_assignment(ctx: &mut BuildContext<'_>, scopes: &mut ScriptScopes, node: Node<'_>, state: &EnvState) {
    let is_aug = node.kind() == "augmented_assignment_expression";
    if is_aug && !LOGICAL_ASSIGN_OPS.contains(&ctx.parsed.text_of(node.child_by_field_name("operator")).unwrap_or("")) {
        return;
    }
    let left = node.child_by_field_name("left");
    let right = node.child_by_field_name("right");
    let Some(left) = left else {
        return;
    };
    if left.kind() != "identifier" {
        if !is_aug {
            record_pattern_assignment(ctx, scopes, node, left, right, state);
        }
        return;
    }
    let name = ctx.parsed.node_text(left);
    let (active, proven, proc_vars) = state;
    let level = env_expr_level(ctx.parsed, right, ctx.bindings, scopes, active, proven, proc_vars);
    let is_proc = real_process_node(ctx.parsed, right, ctx.bindings, scopes, proc_vars);
    if !(is_aug && level == ENV_NONE && !is_proc) {
        append_to_declaring_scope(node, name, ctx.table, node.end_byte(), level, is_proc);
    }
}

fn record_declarator(ctx: &mut BuildContext<'_>, scopes: &mut ScriptScopes, node: Node<'_>, state: &EnvState) {
    let is_var = node
        .parent()
        .is_some_and(|parent| parent.kind() == "variable_declaration");
    let Some(owner) = owner_scope(node, is_var) else {
        return;
    };
    if !ctx.table.contains_key(&owner.id()) {
        return;
    }
    let left = node.child_by_field_name("name");
    let value = node.child_by_field_name("value");
    let Some(left) = left else {
        return;
    };
    if left.kind() != "identifier" {
        let (alias, level) = if left.kind() == "object_pattern" {
            object_pattern_target(ctx.parsed, ctx.bindings, scopes, left, value, state)
        } else {
            (None, ENV_NONE)
        };
        for bound in bound_names(ctx.parsed, Some(left)) {
            if let Some(timeline) = ctx.table.get_mut(&owner.id()) {
                timeline.record(
                    node,
                    owner,
                    &bound,
                    node.end_byte(),
                    if Some(&bound) == alias.as_ref() {
                        level
                    } else {
                        ENV_NONE
                    },
                    false,
                );
            }
        }
        return;
    }
    let name = ctx.parsed.node_text(left).to_string();
    let (active, proven, proc_vars) = state;
    let level = env_expr_level(ctx.parsed, value, ctx.bindings, scopes, active, proven, proc_vars);
    let is_proc = real_process_node(ctx.parsed, value, ctx.bindings, scopes, proc_vars);
    if let Some(timeline) = ctx.table.get_mut(&owner.id()) {
        timeline.record(node, owner, &name, node.end_byte(), level, is_proc);
    }
}

fn record_object_assign(ctx: &mut BuildContext<'_>, scopes: &mut ScriptScopes, node: Node<'_>, state: &EnvState) {
    let (name, sources) = object_assign_target_and_sources(ctx.parsed, node);
    let Some(name) = name else {
        return;
    };
    if sources.is_empty() {
        return;
    }
    let (active, proven, proc_vars) = state;
    let level = sources
        .into_iter()
        .map(|source| {
            env_expr_level(
                ctx.parsed,
                Some(source),
                ctx.bindings,
                scopes,
                active,
                proven,
                proc_vars,
            )
        })
        .max()
        .unwrap_or(ENV_NONE);
    if level > ENV_NONE {
        append_to_declaring_scope(node, &name, ctx.table, node.end_byte(), level, false);
    }
}

fn record_for_in_clear(ctx: &mut BuildContext<'_>, _scopes: &mut ScriptScopes, node: Node<'_>, state: &EnvState) {
    let kind = ctx.parsed.text_of(node.child_by_field_name("kind"));
    if !matches!(kind, None | Some("var")) {
        return;
    }
    let Some(left) = node.child_by_field_name("left") else {
        return;
    };
    let body = node.child_by_field_name("body");
    let start = body.map_or(left.end_byte(), |body| body.start_byte());
    let (_, proven, proc_vars) = state;
    for bound in bound_names(ctx.parsed, Some(left)) {
        if body.is_some() && (proven.contains(&bound) || proc_vars.contains(&bound)) {
            record_loop_scoped_clear(node, &bound, ctx.table, start, body.expect("body"));
        } else {
            append_to_declaring_scope(node, &bound, ctx.table, start, ENV_NONE, false);
        }
    }
}

fn seed_declared_names(table: &mut ScopeTable, parsed: &ParsedFile) {
    for scope in parsed.nodes_of(DECLARING_SCOPES) {
        let for_kind = if scope.kind() == "for_in_statement" {
            parsed.text_of(scope.child_by_field_name("kind"))
        } else {
            Some("")
        };
        let Some(for_kind) = for_kind else {
            continue;
        };
        let target = if FUNCTION_KINDS.contains(&scope.kind()) {
            scope
                .child_by_field_name("parameters")
                .or_else(|| scope.child_by_field_name("parameter"))
        } else {
            let field = match scope.kind() {
                "catch_clause" => "parameter",
                "for_in_statement" => "left",
                _ => "",
            };
            scope.child_by_field_name(field)
        };
        let owner = if for_kind == "var" {
            owner_scope(scope, true)
        } else {
            Some(scope)
        };
        if let Some(owner) = owner {
            if let Some(timeline) = table.get_mut(&owner.id()) {
                timeline.declared.extend(bound_names(parsed, target));
            }
        }
    }
    for declaration in parsed.nodes_of(&["variable_declarator"]) {
        let is_var = declaration
            .parent()
            .is_some_and(|parent| parent.kind() == "variable_declaration");
        if let Some(owner) = owner_scope(declaration, is_var) {
            if let Some(timeline) = table.get_mut(&owner.id()) {
                timeline
                    .declared
                    .extend(bound_names(parsed, declaration.child_by_field_name("name")));
            }
        }
    }
    for named in parsed.nodes_of(&["function_declaration", "class_declaration"]) {
        if let Some(owner) = owner_scope(named, false) {
            if let Some(timeline) = table.get_mut(&owner.id()) {
                timeline
                    .declared
                    .extend(bound_names(parsed, named.child_by_field_name("name")));
            }
        }
    }
}

fn build_script_scopes<'a>(
    parsed: &'a ParsedFile,
    bindings: &HashMap<String, String>,
    scopes: &mut ScriptScopes,
) -> ScopeTable {
    let mut table: ScopeTable = HashMap::new();
    for scope in parsed.nodes_of(DECLARING_SCOPES) {
        table.insert(scope.id(), ScopeTimeline::default());
    }
    seed_declared_names(&mut table, parsed);
    let mut kinds: Vec<&str> = FUNCTION_KINDS.to_vec();
    kinds.extend(HANDLER_KINDS);
    let mut events = parsed.nodes_of(&kinds);
    events.sort_by_key(|node| script_event_order(*node));
    for node in events {
        let state = script_state_at(node, &table);
        if FUNCTION_KINDS.contains(&node.kind()) {
            let (_, proven, proc_vars) = &state;
            let seeded = seed_fn_param_events(parsed, node, bindings, scopes, proven, proc_vars);
            if let Some(timeline) = table.get_mut(&node.id()) {
                timeline.events.extend(seeded);
            }
            continue;
        }
        let mut ctx = BuildContext {
            parsed,
            bindings,
            table: &mut table,
        };
        if node.kind() == "variable_declarator" {
            record_declarator(&mut ctx, scopes, node, &state);
        } else if matches!(node.kind(), "assignment_expression" | "augmented_assignment_expression") {
            record_assignment(&mut ctx, scopes, node, &state);
        } else if node.kind() == "call_expression" {
            record_object_assign(&mut ctx, scopes, node, &state);
        } else if node.kind() == "for_in_statement" {
            record_for_in_clear(&mut ctx, scopes, node, &state);
        }
    }
    table
}

fn object_type_props(parsed: &ParsedFile, type_ann: Option<Node<'_>>) -> HashMap<String, String> {
    let Some(object_type) = type_ann.and_then(|type_ann| {
        named_children(type_ann)
            .into_iter()
            .find(|child| child.kind() == "object_type")
    }) else {
        return HashMap::new();
    };
    let mut props = HashMap::new();
    for signature in named_children(object_type) {
        if signature.kind() != "property_signature" {
            continue;
        }
        let Some(key) = signature.child_by_field_name("name") else {
            continue;
        };
        let name = if key.kind() == "string" {
            script_string_or_none(parsed, Some(key))
        } else {
            parsed.text_of(Some(key)).map(str::to_string)
        };
        if let (Some(name), Some(annotation)) = (name, parsed.text_of(signature.child_by_field_name("type"))) {
            props.insert(name, annotation.to_string());
        }
    }
    props
}

fn pattern_entry<'tree>(
    parsed: &ParsedFile,
    child: Node<'tree>,
) -> (Option<String>, Option<String>, Option<Node<'tree>>) {
    if child.kind() == "shorthand_property_identifier_pattern" {
        let name = parsed.text_of(Some(child)).map(str::to_string);
        return (name.clone(), name, None);
    }
    if child.kind() == "object_assignment_pattern" {
        let name = parsed.text_of(child.child_by_field_name("left")).map(str::to_string);
        return (name.clone(), name, child.child_by_field_name("right"));
    }
    if child.kind() != "pair_pattern" {
        return (None, None, None);
    }
    let property = property_key_name(parsed, child.child_by_field_name("key"));
    let value = child.child_by_field_name("value");
    let default = value
        .filter(|value| value.kind() == "assignment_pattern")
        .and_then(|value| value.child_by_field_name("right"));
    let target = value.and_then(|value| {
        if value.kind() == "assignment_pattern" {
            value.child_by_field_name("left")
        } else {
            Some(value)
        }
    });
    let local = target
        .filter(|target| target.kind() == "identifier")
        .and_then(|target| parsed.text_of(Some(target)))
        .map(str::to_string);
    (local, property, default)
}

fn destructured_env_alias(parsed: &ParsedFile, pattern: Node<'_>) -> Option<String> {
    for child in named_children(pattern) {
        let (local, property, _) = pattern_entry(parsed, child);
        if property.as_deref() == Some("env") {
            if local.is_some() {
                return local;
            }
        }
    }
    None
}

fn destructured_rest_alias(parsed: &ParsedFile, pattern: Node<'_>) -> Option<String> {
    for child in named_children(pattern) {
        if child.kind() != "rest_pattern" {
            continue;
        }
        if let Some(inner) = first_non_comment_child(child).filter(|inner| inner.kind() == "identifier") {
            return parsed.text_of(Some(inner)).map(str::to_string);
        }
    }
    None
}

fn extract_script_param<'tree>(
    parsed: &ParsedFile,
    param: Node<'tree>,
) -> (Option<String>, Option<String>, Option<Node<'tree>>) {
    if param.kind() == "identifier" {
        return (parsed.text_of(Some(param)).map(str::to_string), None, None);
    }
    if param.kind() == "assignment_pattern" {
        let left = param.child_by_field_name("left");
        let name = left
            .filter(|left| left.kind() == "identifier")
            .and_then(|left| parsed.text_of(Some(left)))
            .map(str::to_string);
        return (name, None, param.child_by_field_name("right"));
    }
    if matches!(param.kind(), "required_parameter" | "optional_parameter") {
        let pattern = param.child_by_field_name("pattern");
        let name = pattern
            .filter(|pattern| pattern.kind() == "identifier")
            .and_then(|pattern| parsed.text_of(Some(pattern)))
            .map(str::to_string);
        return (
            name,
            parsed.text_of(param.child_by_field_name("type")).map(str::to_string),
            param.child_by_field_name("value"),
        );
    }
    (None, None, None)
}

fn param_object_pattern<'tree>(param: Node<'tree>) -> Option<Node<'tree>> {
    let pattern = if param.kind() == "object_pattern" {
        Some(param)
    } else {
        param
            .child_by_field_name("pattern")
            .or_else(|| param.child_by_field_name("left"))
    }?;
    (pattern.kind() == "object_pattern").then_some(pattern)
}

fn destructured_param_entries<'tree>(
    parsed: &ParsedFile,
    param: Node<'tree>,
) -> Vec<(String, String, Option<String>, Option<Node<'tree>>)> {
    let Some(pattern) = param_object_pattern(param) else {
        return Vec::new();
    };
    let prop_types = object_type_props(parsed, param.child_by_field_name("type"));
    let mut entries = Vec::new();
    for child in named_children(pattern) {
        let (local, property, default) = pattern_entry(parsed, child);
        if let (Some(local), Some(property)) = (local, property) {
            entries.push((local, property.clone(), prop_types.get(&property).cloned(), default));
        }
    }
    entries
}

fn destructured_entry_level(
    parsed: &ParsedFile,
    property: &str,
    property_annotation: Option<&str>,
    property_default: Option<Node<'_>>,
    bindings: &HashMap<String, String>,
    scopes: &mut ScriptScopes,
    proven: &HashSet<String>,
    proc_vars: &HashSet<String>,
) -> i32 {
    if is_env_value_expr(parsed, property_default, bindings, scopes, proven, proc_vars)
        || property_annotation.is_some_and(is_process_env_type)
    {
        return ENV_PROVEN;
    }
    if SCRIPT_ENV_PARAM_NAMES.contains(&property) && property_annotation.is_some_and(is_js_env_annotation) {
        return ENV_INFERRED;
    }
    ENV_NONE
}

fn seed_rest_param(
    parsed: &ParsedFile,
    param: Node<'_>,
    bindings: &HashMap<String, String>,
    scopes: &mut ScriptScopes,
    proven: &HashSet<String>,
    proc_vars: &HashSet<String>,
    events: &mut HashMap<String, Vec<TimelineEntry<i32>>>,
) {
    let Some(pattern) = param_object_pattern(param) else {
        return;
    };
    let Some(rest) = destructured_rest_alias(parsed, pattern) else {
        return;
    };
    let default = param
        .child_by_field_name("value")
        .or_else(|| param.child_by_field_name("right"));
    if is_process_env_type(parsed.text_of(param.child_by_field_name("type")).unwrap_or(""))
        || is_env_value_expr(parsed, default, bindings, scopes, proven, proc_vars)
    {
        events.insert(rest, vec![(0usize, None, Vec::new(), ENV_PROVEN)]);
    }
}

fn seed_single_param(
    parsed: &ParsedFile,
    param: Node<'_>,
    bindings: &HashMap<String, String>,
    scopes: &mut ScriptScopes,
    proven: &HashSet<String>,
    proc_vars: &HashSet<String>,
    inferred_cb: bool,
    events: &mut HashMap<String, Vec<TimelineEntry<i32>>>,
) {
    let (name, annotation, default) = extract_script_param(parsed, param);
    if let Some(name) = name {
        if annotation.is_none()
            && inferred_cb
            && !is_env_value_expr(parsed, default, bindings, scopes, proven, proc_vars)
        {
            return;
        }
        let level = script_param_env_level(
            parsed,
            &name,
            annotation.as_deref(),
            default,
            bindings,
            scopes,
            proven,
            proc_vars,
        );
        if level > ENV_NONE {
            events.insert(name, vec![(0usize, None, Vec::new(), level)]);
        }
        return;
    }
    for (local, property, property_annotation, property_default) in destructured_param_entries(parsed, param) {
        let level = destructured_entry_level(
            parsed,
            &property,
            property_annotation.as_deref(),
            property_default,
            bindings,
            scopes,
            proven,
            proc_vars,
        );
        if level > ENV_NONE {
            events.insert(local, vec![(0usize, None, Vec::new(), level)]);
        }
    }
    seed_rest_param(parsed, param, bindings, scopes, proven, proc_vars, events);
}

fn seed_fn_param_events(
    parsed: &ParsedFile,
    function: Node<'_>,
    bindings: &HashMap<String, String>,
    scopes: &mut ScriptScopes,
    proven: &HashSet<String>,
    proc_vars: &HashSet<String>,
) -> HashMap<String, Vec<TimelineEntry<i32>>> {
    let mut events = HashMap::new();
    let params = function
        .child_by_field_name("parameters")
        .or_else(|| function.child_by_field_name("parameter"));
    let Some(params) = params else {
        return events;
    };
    let inferred_cb = is_inferred_callback(parsed, function);
    let param_nodes = if params.kind() == "formal_parameters" {
        named_children(params)
    } else {
        vec![params]
    };
    for param in param_nodes {
        seed_single_param(
            parsed,
            param,
            bindings,
            scopes,
            proven,
            proc_vars,
            inferred_cb,
            &mut events,
        );
    }
    events
}

fn destructured_keys(parsed: &ParsedFile, pattern: Node<'_>) -> Vec<String> {
    let has_rest = named_children(pattern)
        .iter()
        .any(|child| child.kind() == "rest_pattern");
    let mut keys = Vec::new();
    for child in named_children(pattern) {
        if has_rest && is_discarded_pair(parsed, child) {
            continue;
        }
        let key = match child.kind() {
            "shorthand_property_identifier_pattern" => parsed.text_of(Some(child)).map(str::to_string),
            "object_assignment_pattern" => child
                .child_by_field_name("left")
                .filter(|left| left.kind() == "shorthand_property_identifier_pattern")
                .and_then(|left| parsed.text_of(Some(left)))
                .map(str::to_string),
            "pair_pattern" => property_key_name(parsed, child.child_by_field_name("key")),
            _ => None,
        };
        if let Some(key) = key {
            keys.push(key);
        }
    }
    keys
}

fn is_discarded_pair(parsed: &ParsedFile, child: Node<'_>) -> bool {
    if child.kind() != "pair_pattern" {
        return false;
    }
    child
        .child_by_field_name("value")
        .is_some_and(|value| value.kind() == "identifier" && parsed.node_text(value).starts_with('_'))
}

fn env_pair_pattern<'tree>(parsed: &ParsedFile, child: Node<'tree>) -> Option<Node<'tree>> {
    if child.kind() != "pair_pattern"
        || property_key_name(parsed, child.child_by_field_name("key")).as_deref() != Some("env")
    {
        return None;
    }
    let mut value = child.child_by_field_name("value");
    if let Some(inner) = value.filter(|value| value.kind() == "assignment_pattern") {
        value = inner.child_by_field_name("left");
    }
    value.filter(|value| value.kind() == "object_pattern")
}

fn nested_process_env_keys(parsed: &ParsedFile, pattern: Node<'_>) -> Vec<String> {
    for child in named_children(pattern) {
        if let Some(nested) = env_pair_pattern(parsed, child) {
            return destructured_keys(parsed, nested);
        }
    }
    Vec::new()
}

fn is_destructured_env_read(
    parsed: &ParsedFile,
    node: Node<'_>,
    left: Option<Node<'_>>,
    value: Option<Node<'_>>,
    bindings: &HashMap<String, String>,
    scopes: &mut ScriptScopes,
    table: &ScopeTable,
) -> bool {
    let Some(left) = left.filter(|left| left.kind() == "object_pattern") else {
        return false;
    };
    let Some(value) = value else {
        return false;
    };
    let (active, _, proc_vars) = script_state_at(node, table);
    if real_process_node(parsed, Some(value), bindings, scopes, &proc_vars) {
        return nested_process_env_keys(parsed, left)
            .into_iter()
            .any(|key| is_script_app_setting(&key, false));
    }
    let keys = destructured_keys(parsed, left);
    if real_process_env(parsed, Some(value), bindings, scopes, &proc_vars) {
        return keys.into_iter().any(|key| is_script_app_setting(&key, false));
    }
    if is_env_value_expr(parsed, Some(value), bindings, scopes, &active, &proc_vars) {
        return keys.into_iter().any(|key| is_script_app_setting(&key, true));
    }
    false
}

fn destructured_env_lines(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    scopes: &mut ScriptScopes,
    table: &ScopeTable,
) -> Vec<usize> {
    let mut lines = Vec::new();
    for node in parsed.nodes_of(&["variable_declarator", "assignment_expression"]) {
        let (left_field, value_field) = if node.kind() == "variable_declarator" {
            ("name", "value")
        } else {
            ("left", "right")
        };
        if is_destructured_env_read(
            parsed,
            node,
            node.child_by_field_name(left_field),
            node.child_by_field_name(value_field),
            bindings,
            scopes,
            table,
        ) {
            lines.push(line_of(node));
        }
    }
    lines
}

fn has_upper_setting(keys: &[String]) -> bool {
    keys.iter().any(|key| is_script_app_setting(key, true))
}

fn destructured_param_lines(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    scopes: &mut ScriptScopes,
    table: &ScopeTable,
) -> Vec<usize> {
    let mut lines = Vec::new();
    for param in parsed.nodes_of(&["required_parameter", "optional_parameter", "assignment_pattern"]) {
        let Some(parent) = param.parent().filter(|parent| parent.kind() == "formal_parameters") else {
            continue;
        };
        let Some(owner) = parent.parent().filter(|owner| FUNCTION_KINDS.contains(&owner.kind())) else {
            continue;
        };
        let _ = owner;
        let pattern = param
            .child_by_field_name("pattern")
            .or_else(|| param.child_by_field_name("left"));
        let Some(pattern) = pattern.filter(|pattern| pattern.kind() == "object_pattern") else {
            continue;
        };
        let default = param
            .child_by_field_name("value")
            .or_else(|| param.child_by_field_name("right"));
        let (_, proven, proc_vars) = script_state_at(param, table);
        let is_env_param = is_process_env_type(parsed.text_of(param.child_by_field_name("type")).unwrap_or(""))
            || is_env_value_expr(parsed, default, bindings, scopes, &proven, &proc_vars);
        if is_env_param && has_upper_setting(&destructured_keys(parsed, pattern)) {
            lines.push(line_of(param));
        }
    }
    lines
}

fn module_script_string_constants(parsed: &ParsedFile) -> HashMap<String, String> {
    let mut constants = HashMap::new();
    for declaration in parsed.nodes_of(&["variable_declarator"]) {
        if !is_top_level_const(parsed, declaration) {
            continue;
        }
        let left = declaration.child_by_field_name("name");
        let value = script_string_or_none(parsed, unwrap_script_expr(declaration.child_by_field_name("value")));
        if let (Some(left), Some(value)) = (left, value) {
            if left.kind() == "identifier" {
                constants.insert(parsed.node_text(left).to_string(), value);
            }
        }
    }
    constants
}

fn is_top_level_const(parsed: &ParsedFile, declaration: Node<'_>) -> bool {
    let Some(parent) = declaration
        .parent()
        .filter(|parent| parent.kind() == "lexical_declaration")
    else {
        return false;
    };
    if !parsed.text_of(Some(parent)).unwrap_or("").starts_with("const") {
        return false;
    }
    let Some(owner) = parent.parent() else {
        return false;
    };
    owner.kind() == "program"
        || (owner.kind() == "export_statement" && owner.parent().is_some_and(|grand| grand.kind() == "program"))
}

fn resolved_script_key(
    parsed: &ParsedFile,
    key_node: Option<Node<'_>>,
    constants: &HashMap<String, String>,
    table: &ScopeTable,
) -> Option<String> {
    let inner = unwrap_script_expr(key_node)?;
    if let Some(literal) = script_string_or_none(parsed, Some(inner)) {
        return Some(literal);
    }
    if inner.kind() != "identifier" {
        return None;
    }
    let name = parsed.node_text(inner);
    if is_script_locally_shadowed(inner, name, table) {
        return None;
    }
    constants.get(name).cloned()
}

fn map_call_subject_and_key<'tree>(
    parsed: &ParsedFile,
    call: Node<'tree>,
    constants: &HashMap<String, String>,
    table: &ScopeTable,
) -> (Option<Node<'tree>>, Option<String>) {
    let Some(function) = call
        .child_by_field_name("function")
        .filter(|function| function.kind() == "member_expression")
    else {
        return (None, None);
    };
    if !MAP_LOOKUP_METHODS.contains(&parsed.text_of(function.child_by_field_name("property")).unwrap_or("")) {
        return (None, None);
    }
    let Some(args) = call.child_by_field_name("arguments") else {
        return (None, None);
    };
    let Some(first) = first_non_comment_child(args) else {
        return (None, None);
    };
    (
        function.child_by_field_name("object"),
        resolved_script_key(parsed, Some(first), constants, table),
    )
}

fn map_get_lines(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    scopes: &mut ScriptScopes,
    table: &ScopeTable,
    constants: &HashMap<String, String>,
) -> Vec<usize> {
    let mut lines = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        let (object, key) = map_call_subject_and_key(parsed, call, constants, table);
        let Some(key) = key else {
            continue;
        };
        let (active, _, proc_vars) = script_state_at(call, table);
        if is_script_app_setting(&key, true) && is_env_value_expr(parsed, object, bindings, scopes, &active, &proc_vars)
        {
            lines.push(line_of(call));
        }
    }
    lines
}

fn is_script_node_read(
    parsed: &ParsedFile,
    node: Node<'_>,
    bindings: &HashMap<String, String>,
    scopes: &mut ScriptScopes,
    table: &ScopeTable,
    constants: &HashMap<String, String>,
) -> bool {
    let index = if node.kind() == "subscript_expression" {
        unwrap_script_expr(node.child_by_field_name("index"))
    } else {
        None
    };
    let is_shadowed_key = index
        .filter(|index| index.kind() == "identifier")
        .is_some_and(|index| is_script_locally_shadowed(index, parsed.node_text(index), table));
    let Some((object, key)) = member_or_subscript_key(parsed, node, Some(constants), is_shadowed_key) else {
        return false;
    };
    let (active, _, proc_vars) = script_state_at(node, table);
    if real_process_env(parsed, Some(object), bindings, scopes, &proc_vars) && is_script_app_setting(&key, false) {
        return true;
    }
    is_script_app_setting(&key, true) && is_env_value_expr(parsed, Some(object), bindings, scopes, &active, &proc_vars)
}

fn in_operator_lines(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    scopes: &mut ScriptScopes,
    table: &ScopeTable,
    constants: &HashMap<String, String>,
) -> Vec<usize> {
    let mut lines = Vec::new();
    for expression in parsed.nodes_of(&["binary_expression"]) {
        if parsed.text_of(expression.child_by_field_name("operator")) != Some("in") {
            continue;
        }
        let Some(key) = resolved_script_key(parsed, expression.child_by_field_name("left"), constants, table) else {
            continue;
        };
        let (active, _, proc_vars) = script_state_at(expression, table);
        let right = expression.child_by_field_name("right");
        if (real_process_env(parsed, right, bindings, scopes, &proc_vars) && is_script_app_setting(&key, false))
            || (is_script_app_setting(&key, true)
                && is_env_value_expr(parsed, right, bindings, scopes, &active, &proc_vars))
        {
            lines.push(line_of(expression));
        }
    }
    lines
}

fn forwarded_exprs<'tree>(parsed: &ParsedFile, call: Node<'tree>, exempt_env_prop: bool) -> Vec<Option<Node<'tree>>> {
    let Some(args) = call.child_by_field_name("arguments") else {
        return Vec::new();
    };
    let mut values = Vec::new();
    for arg in named_children(args) {
        values.push(Some(arg));
        if let Some(inner) = unwrap_script_expr(Some(arg)).filter(|inner| inner.kind() == "object") {
            for property in named_children(inner) {
                if exempt_env_prop && property_name(parsed, property).as_deref() == Some("env") {
                    continue;
                }
                if property.kind() == "shorthand_property_identifier" {
                    values.push(Some(property));
                } else if property.kind() == "pair" {
                    values.push(property.child_by_field_name("value"));
                }
            }
        }
    }
    values
}

fn property_name(parsed: &ParsedFile, property: Node<'_>) -> Option<String> {
    if property.kind() == "shorthand_property_identifier" {
        return parsed.text_of(Some(property)).map(str::to_string);
    }
    if property.kind() == "pair" {
        return property_key_name(parsed, property.child_by_field_name("key"));
    }
    None
}

fn effective_callee_node<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> Option<Node<'tree>> {
    let function = unwrap_script_expr(
        call.child_by_field_name("function")
            .or_else(|| call.child_by_field_name("constructor")),
    )?;
    if function.kind() != "call_expression" {
        return Some(function);
    }
    let outer = normalized_callee(parsed, function.child_by_field_name("function"));
    if outer != "promisify" && !outer.ends_with(".promisify") {
        return Some(function);
    }
    let args = function.child_by_field_name("arguments");
    args.and_then(|args| first_non_comment_child(args))
        .and_then(|inner| unwrap_script_expr(Some(inner)))
        .or(Some(function))
}

fn strip_call_apply(callee: &str) -> &str {
    callee
        .strip_suffix(".call")
        .or_else(|| callee.strip_suffix(".apply"))
        .unwrap_or(callee)
}

fn is_exempt_script_forward(
    parsed: &ParsedFile,
    call: Node<'_>,
    callee: &str,
    bindings: &HashMap<String, String>,
    namespaces: &HashSet<String>,
    cjs: &CjsSourceTable,
    scopes: &mut ScriptScopes,
    declared_by_scope: &HashMap<usize, HashSet<String>>,
) -> bool {
    let base_callee = strip_call_apply(callee);
    let head = base_callee.split('.').next().unwrap_or("");
    let (qualified, is_namespace) =
        resolved_callee_source(parsed, call, head, bindings, namespaces, cjs, scopes, declared_by_scope);
    if SAFE_OBJECT_CALLS.contains(&callee) || is_subprocess_callee(base_callee, qualified.as_deref()) {
        return true;
    }
    is_settings_module_target(qualified.as_deref(), '/', is_namespace)
}

fn passes_env(
    parsed: &ParsedFile,
    call: Node<'_>,
    bindings: &HashMap<String, String>,
    scopes: &mut ScriptScopes,
    table: &ScopeTable,
    exempt_env_prop: bool,
) -> bool {
    let (_, proven, proc_vars) = script_state_at(call, table);
    forwarded_exprs(parsed, call, exempt_env_prop)
        .into_iter()
        .any(|expression| is_env_value_expr(parsed, expression, bindings, scopes, &proven, &proc_vars))
}

fn forwarded_process_env_lines(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    scopes: &mut ScriptScopes,
    table: &ScopeTable,
) -> Vec<usize> {
    let (namespaces, cjs) = namespace_and_cjs_sources(parsed);
    let declared_by_scope: HashMap<usize, HashSet<String>> = table
        .iter()
        .map(|(scope_id, timeline)| (*scope_id, timeline.declared.clone()))
        .collect();
    let mut lines = Vec::new();
    let calls: Vec<Node<'_>> = parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .chain(parsed.nodes_of(&["new_expression"]))
        .collect();
    for call in calls {
        let callee = effective_callee_node(parsed, call)
            .map(|node| normalized_callee(parsed, Some(node)))
            .unwrap_or_default();
        if is_exempt_script_forward(
            parsed,
            call,
            &callee,
            bindings,
            &namespaces,
            &cjs,
            scopes,
            &declared_by_scope,
        ) {
            continue;
        }
        let exempt_env_prop = is_command_runner_callee(strip_call_apply(&callee));
        if passes_env(parsed, call, bindings, scopes, table, exempt_env_prop) {
            lines.push(line_of(call));
        }
    }
    lines
}

pub fn script_read_lines(parsed: &ParsedFile) -> Vec<usize> {
    if parsed.is_test
        || AMBIENT_DECLARATION_SUFFIXES
            .iter()
            .any(|suffix| parsed.path.ends_with(suffix))
        || is_settings_file(parsed, true)
    {
        return Vec::new();
    }
    let mut bindings: HashMap<String, String> = script_bindings(parsed).into_iter().collect();
    bindings.extend(import_require_bindings(parsed));
    let mut scopes = ScriptScopes::new();
    let table = build_script_scopes(parsed, &bindings, &mut scopes);
    let has_env_vars = has_any_env_vars(&table);
    let has_process = parsed.text.contains("process")
        || bindings
            .values()
            .any(|value| matches!(value.as_str(), "process/env" | "node:process/env"));
    let mut lines: HashSet<usize> = destructured_param_lines(parsed, &bindings, &mut scopes, &table)
        .into_iter()
        .collect();
    if !has_process && !has_env_vars {
        let mut sorted: Vec<usize> = lines.into_iter().collect();
        sorted.sort_unstable();
        return sorted;
    }
    let constants = module_script_string_constants(parsed);
    lines.extend(forwarded_process_env_lines(parsed, &bindings, &mut scopes, &table));
    lines.extend(destructured_env_lines(parsed, &bindings, &mut scopes, &table));
    lines.extend(map_get_lines(parsed, &bindings, &mut scopes, &table, &constants));
    lines.extend(in_operator_lines(parsed, &bindings, &mut scopes, &table, &constants));
    for node in parsed
        .nodes_of(&["member_expression"])
        .into_iter()
        .chain(parsed.nodes_of(&["subscript_expression"]))
    {
        if is_script_node_read(parsed, node, &bindings, &mut scopes, &table, &constants) {
            lines.insert(line_of(node));
        }
    }
    let mut sorted: Vec<usize> = lines.into_iter().collect();
    sorted.sort_unstable();
    sorted
}
