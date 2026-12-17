//! SAFE-1 Python env-read analysis: scoped bindings, env-source flow, branch
//! timelines, forwarding, and read detection.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use super::branches::{
    PY_FN_KINDS, PY_SCOPE_KINDS, py_block_terminates, py_branch_info, py_branch_node, py_can_cap_branch,
    py_finally_has_jump, py_handler_block, py_try_body_clear_window, py_try_skips,
};
use super::rules::{
    PY_ENV_PARAM_NAMES, is_app_setting, is_command_runner_callee, is_settings_file, is_settings_module_target,
    is_subprocess_callee, is_upper_app_setting,
};
use super::timeline::{
    ExpiryRange, SkipRanges, TimelineEntry, branch_ends_cleared, cap_branch_entries, latest_entry_before,
};
use crate::checks::boundaries::data_flow::common::{
    dotted_name, py_first_non_comment, py_non_comment_children, unwrap_parens,
};
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::{module_statements, owned_nodes};
use crate::syntax::python_calls::{keyword_values, positional_arguments, qualified_callee};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::python_strings::is_constant_string;
use crate::syntax::{ParsedFile, line_of, named_children};

pub const ENV_NONE: i32 = 0;
pub const ENV_INFERRED: i32 = 1;
pub const ENV_PROVEN: i32 = 2;

pub type EnvEvents<'tree> = HashMap<String, Vec<TimelineEntry<i32>>>;
pub type EnvScopes<'tree> = HashMap<usize, (EnvEvents<'tree>, HashSet<String>)>;

const IMPORT_OWNERS: &[&str] = &["function_definition", "lambda", "class_definition"];
const ENV_MAPPING_BASES: &[&str] = &["Mapping", "MutableMapping", "dict", "Dict", "_Environ"];
const NON_MAPPING_LITERALS: &[&str] = &[
    "string",
    "concatenated_string",
    "integer",
    "float",
    "true",
    "false",
    "list",
    "tuple",
    "set",
];
const WRAPPER_CALLS: &[&str] = &[
    "dict",
    "MappingProxyType",
    "types.MappingProxyType",
    "copy.copy",
    "copy.deepcopy",
];
const STOP_SCOPES: &[&str] = &["function_definition", "lambda", "class_definition"];
const BODY_EVENT_KINDS: &[&str] = &[
    "assignment",
    "augmented_assignment",
    "named_expression",
    "call",
    "for_statement",
    "with_statement",
    "function_definition",
    "class_definition",
    "import_statement",
    "import_from_statement",
];
const OUTER_DECL_KINDS: &[&str] = &["global_statement", "nonlocal_statement"];
const COMPREHENSION_KINDS: &[&str] = &[
    "list_comprehension",
    "set_comprehension",
    "dictionary_comprehension",
    "generator_expression",
];
const PATTERN_CONTAINERS: &[&str] = &[
    "pattern_list",
    "tuple_pattern",
    "list_pattern",
    "list_splat_pattern",
    "splat_pattern",
    "case_pattern",
    "union_pattern",
];
const PATTERN_PARENT_KINDS: &[&str] = &["case_pattern", "keyword_pattern", "union_pattern", "as_pattern_target"];
const ENVIRONMENT_CALLS: &[&str] = &[
    "os.environ.get",
    "os.environ.pop",
    "os.environ.setdefault",
    "os.environb.get",
    "os.environb.pop",
    "os.environb.setdefault",
    "os.getenv",
    "os.getenvb",
];
const DISCARDABLE_ENV_CALLS: &[&str] = &[
    "os.environ.pop",
    "os.environ.setdefault",
    "os.environb.pop",
    "os.environb.setdefault",
];
const WRITE_CONTAINERS: &[&str] = &[
    "expression_list",
    "pattern_list",
    "tuple_pattern",
    "list_pattern",
    "parenthesized_expression",
    "list",
    "tuple",
];
const SETTINGS_BASES: &[&str] = &["pydantic_settings", "pydantic.BaseSettings", "pydantic.v1.BaseSettings"];
const INSPECTION_BUILTINS: &[&str] = &[
    "isinstance",
    "issubclass",
    "len",
    "bool",
    "sorted",
    "list",
    "set",
    "frozenset",
    "tuple",
    "iter",
    "type",
    "id",
    "repr",
    "str",
    "hash",
    "dir",
    "vars",
    "enumerate",
    "any",
    "all",
    "dict.fromkeys",
];

static WRAPPER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:typing\.)?(Optional|Annotated|Union)\[(.+)]$").expect("valid wrapper regex"));

fn has_matching_outer_parens(text: &str) -> bool {
    if text.len() < 2 || !text.starts_with('(') || !text.ends_with(')') {
        return false;
    }
    let mut depth = 0i32;
    for ch in text[..text.len() - 1].chars() {
        match ch {
            '[' | '(' | '{' => depth += 1,
            ']' | ')' | '}' => depth -= 1,
            _ => {}
        }
        if depth <= 0 {
            return false;
        }
    }
    depth == 1
}

fn split_top_level(text: &str, separator: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    for (index, ch) in text.char_indices() {
        match ch {
            '[' | '(' | '{' => depth += 1,
            ']' | ')' | '}' => depth -= 1,
            _ if ch == separator && depth == 0 => {
                parts.push(&text[start..index]);
                start = index + ch.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

fn is_whole_quoted(text: &str) -> bool {
    if text.len() < 2 {
        return false;
    }
    let bytes = text.as_bytes();
    let first = bytes[0] as char;
    first == bytes[bytes.len() - 1] as char && matches!(first, '\'' | '"') && !text[1..text.len() - 1].contains(first)
}

fn unparen(mut text: &str) -> &str {
    while has_matching_outer_parens(text) || is_whole_quoted(text) {
        text = &text[1..text.len() - 1];
    }
    text
}

fn strip_none_union(text: &str) -> String {
    let non_none: Vec<&str> = split_top_level(text, '|')
        .into_iter()
        .filter(|part| !part.is_empty() && unparen(part) != "None")
        .collect();
    if non_none.len() == 1 {
        non_none[0].to_string()
    } else {
        text.to_string()
    }
}

fn unwrap_wrapper(text: &str) -> String {
    let Some(captures) = WRAPPER_RE.captures(text) else {
        return text.to_string();
    };
    let kind = captures.get(1).map(|found| found.as_str()).unwrap_or("");
    let inner = captures.get(2).map(|found| found.as_str()).unwrap_or("");
    if kind == "Optional" {
        return inner.to_string();
    }
    let parts = split_top_level(inner, ',');
    if kind == "Annotated" {
        return parts.first().map_or_else(|| text.to_string(), |part| part.to_string());
    }
    let non_none: Vec<&str> = parts
        .into_iter()
        .filter(|part| !part.is_empty() && unparen(part) != "None")
        .collect();
    if non_none.len() == 1 {
        non_none[0].to_string()
    } else {
        text.to_string()
    }
}

fn strip_optional(text: &str) -> String {
    let mut compact: String = text.split_whitespace().collect();
    loop {
        let unwrapped = unwrap_wrapper(&strip_none_union(unparen(&compact)));
        if unwrapped == compact {
            return compact;
        }
        compact = unwrapped;
    }
}

fn parsed_mapping_base(text: &str) -> (String, bool, String) {
    let cleaned = strip_optional(text);
    match cleaned.split_once('[') {
        Some((head, rest)) => (
            head.rsplit('.').next().unwrap_or("").to_string(),
            true,
            rest.to_string(),
        ),
        None => (
            cleaned.rsplit('.').next().unwrap_or("").to_string(),
            false,
            String::new(),
        ),
    }
}

fn is_environ_type_annotation(text: &str) -> bool {
    let (base, bracket, rest) = parsed_mapping_base(text);
    if base != "_Environ" {
        return false;
    }
    if !bracket {
        return true;
    }
    rest.ends_with(']') && matches!(&rest[..rest.len() - 1], "str" | "bytes")
}

fn is_env_mapping_annotation(text: &str) -> bool {
    let (base, bracket, rest) = parsed_mapping_base(text);
    if !ENV_MAPPING_BASES.contains(&base.as_str()) {
        return false;
    }
    if !bracket {
        return true;
    }
    if !rest.ends_with(']') {
        return false;
    }
    let inner = &rest[..rest.len() - 1];
    if base == "_Environ" {
        return matches!(inner, "str" | "bytes");
    }
    let parts = split_top_level(inner, ',');
    parts.len() == 2 && strip_optional(parts[0]) == "str" && strip_optional(parts[1]) == "str"
}

fn is_non_mapping_literal(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(inner) = unwrap_parens(node) else {
        return false;
    };
    let _ = parsed;
    NON_MAPPING_LITERALS.contains(&inner.kind())
}

fn splat_name(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if matches!(node.kind(), "list_splat_pattern" | "dictionary_splat_pattern") {
        if let Some(first) = py_first_non_comment(node) {
            return (first.kind() == "identifier").then(|| parsed.node_text(first).to_string());
        }
    }
    None
}

fn typed_param_info<'tree>(
    parsed: &ParsedFile,
    param: Node<'tree>,
) -> (Option<String>, Option<String>, Option<Node<'tree>>) {
    let first = py_first_non_comment(param);
    let annotation = parsed.text_of(param.child_by_field_name("type")).map(str::to_string);
    let Some(first) = first else {
        return (None, None, None);
    };
    if first.kind() == "identifier" {
        return (parsed.text_of(Some(first)).map(str::to_string), annotation, None);
    }
    if first.kind() == "list_splat_pattern" {
        return (splat_name(parsed, first), Some("tuple".to_string()), None);
    }
    if first.kind() == "dictionary_splat_pattern" {
        let kw_ann = if annotation.as_deref().is_some_and(|ann| strip_optional(ann) == "str") {
            None
        } else {
            Some("object".to_string())
        };
        return (splat_name(parsed, first), kw_ann, None);
    }
    (None, None, None)
}

fn param_info<'tree>(parsed: &ParsedFile, param: Node<'tree>) -> (Option<String>, Option<String>, Option<Node<'tree>>) {
    if param.kind() == "identifier" {
        return (parsed.text_of(Some(param)).map(str::to_string), None, None);
    }
    if matches!(param.kind(), "default_parameter" | "typed_default_parameter") {
        return (
            parsed.text_of(param.child_by_field_name("name")).map(str::to_string),
            parsed.text_of(param.child_by_field_name("type")).map(str::to_string),
            param.child_by_field_name("value"),
        );
    }
    if param.kind() == "typed_parameter" {
        return typed_param_info(parsed, param);
    }
    if param.kind() == "list_splat_pattern" {
        return (splat_name(parsed, param), Some("tuple".to_string()), None);
    }
    if param.kind() == "dictionary_splat_pattern" {
        return (splat_name(parsed, param), None, None);
    }
    (None, None, None)
}

fn param_env_level(name: &str, annotation: Option<&str>, default_is_env: bool, is_lambda: bool, is_wsgi: bool) -> i32 {
    if default_is_env {
        return ENV_PROVEN;
    }
    if is_lambda || (is_wsgi && matches!(name, "env" | "environ")) {
        return ENV_NONE;
    }
    if annotation.is_some_and(is_environ_type_annotation) {
        return ENV_PROVEN;
    }
    if PY_ENV_PARAM_NAMES.contains(&name) {
        if annotation.is_none() || annotation.is_some_and(is_env_mapping_annotation) {
            return ENV_INFERRED;
        }
        return ENV_NONE;
    }
    ENV_NONE
}

fn pattern_children(node: Node<'_>) -> Vec<Node<'_>> {
    match node.kind() {
        "as_pattern" => node.child_by_field_name("alias").into_iter().collect(),
        "as_pattern_target" | "list_splat_pattern" | "splat_pattern" => node.named_child(0).into_iter().collect(),
        "dict_pattern" => named_children(node)
            .into_iter()
            .filter(|child| child.kind() != "string")
            .collect(),
        "keyword_pattern" => {
            if node.named_child_count() >= 2 {
                node.named_child(1).into_iter().collect()
            } else {
                Vec::new()
            }
        }
        "class_pattern" => named_children(node)
            .into_iter()
            .filter(|child| matches!(child.kind(), "case_pattern" | "splat_pattern"))
            .collect(),
        kind if PATTERN_CONTAINERS.contains(&kind) => named_children(node),
        _ => Vec::new(),
    }
}

fn binding_identifiers(parsed: &ParsedFile, node: Option<Node<'_>>) -> HashSet<String> {
    let Some(node) = node else {
        return HashSet::new();
    };
    if node.kind() == "identifier" {
        let name = parsed.node_text(node);
        return if !name.is_empty() && name != "_" {
            [name.to_string()].into_iter().collect()
        } else {
            HashSet::new()
        };
    }
    if node.kind() == "dotted_name" && node.named_child_count() == 1 {
        if let Some(parent) = node.parent() {
            if PATTERN_PARENT_KINDS.contains(&parent.kind()) {
                return binding_identifiers(parsed, node.named_child(0));
            }
        }
    }
    pattern_children(node)
        .into_iter()
        .flat_map(|child| binding_identifiers(parsed, Some(child)))
        .collect()
}

fn with_bound_names(parsed: &ParsedFile, ancestor: Node<'_>) -> HashSet<String> {
    let clause = named_children(ancestor)
        .into_iter()
        .find(|child| child.kind() == "with_clause");
    let items = clause.map(named_children).unwrap_or_default();
    items
        .into_iter()
        .filter_map(|item| item.child_by_field_name("value"))
        .filter(|value| value.kind() == "as_pattern")
        .flat_map(|value| binding_identifiers(parsed, value.child_by_field_name("alias")))
        .collect()
}

fn block_names(parsed: &ParsedFile, ancestor: Node<'_>) -> HashSet<String> {
    if matches!(ancestor.kind(), "except_clause" | "except_group_clause" | "case_clause") {
        let target_kind = if ancestor.kind() == "case_clause" {
            "case_pattern"
        } else {
            "as_pattern"
        };
        return named_children(ancestor)
            .into_iter()
            .filter(|child| child.kind() == target_kind)
            .flat_map(|child| binding_identifiers(parsed, Some(child)))
            .collect();
    }
    if COMPREHENSION_KINDS.contains(&ancestor.kind()) {
        return named_children(ancestor)
            .into_iter()
            .filter(|child| child.kind() == "for_in_clause")
            .flat_map(|child| binding_identifiers(parsed, child.child_by_field_name("left")))
            .collect();
    }
    HashSet::new()
}

fn block_shadowed_names(parsed: &ParsedFile, node: Node<'_>, stop_at_function: bool) -> HashSet<String> {
    let mut names = HashSet::new();
    for ancestor in ancestors(node) {
        if stop_at_function && PY_FN_KINDS.contains(&ancestor.kind()) {
            break;
        }
        names.extend(block_names(parsed, ancestor));
    }
    names
}

fn is_locally_shadowed(
    parsed: &ParsedFile,
    node: Node<'_>,
    name: &str,
    declared_by_scope: &HashMap<usize, HashSet<String>>,
) -> bool {
    if block_shadowed_names(parsed, node, false).contains(name) {
        return true;
    }
    ancestors(node).into_iter().any(|scope| {
        PY_FN_KINDS.contains(&scope.kind())
            && declared_by_scope
                .get(&scope.id())
                .is_some_and(|declared| declared.contains(name))
    })
}

fn is_in_pytest_hook(parsed: &ParsedFile, node: Node<'_>) -> bool {
    ancestors(node)
        .into_iter()
        .any(|scope| scope.kind() == "function_definition" && parsed.function_name(scope).starts_with("pytest_"))
}

fn py_event_order(node: Node<'_>) -> (i64, i64) {
    if matches!(
        node.kind(),
        "assignment" | "augmented_assignment" | "named_expression" | "call"
    ) {
        return (node.end_byte() as i64, -(node.start_byte() as i64));
    }
    if matches!(node.kind(), "for_statement" | "with_statement") {
        let body = node.child_by_field_name("body");
        let start = body.map_or(node.start_byte(), |body| body.start_byte());
        return (start as i64, -(node.end_byte() as i64));
    }
    (node.start_byte() as i64, -(node.end_byte() as i64))
}

fn outer_declared_names(parsed: &ParsedFile, body: Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    for statement in owned_nodes(body, STOP_SCOPES) {
        if !OUTER_DECL_KINDS.contains(&statement.kind()) {
            continue;
        }
        for child in named_children(statement) {
            if child.kind() == "identifier" {
                names.insert(parsed.node_text(child).to_string());
            }
        }
    }
    names
}

fn py_if_branch_partition<'tree>(
    ancestor: Node<'tree>,
    branch: Node<'tree>,
) -> Option<(
    Node<'tree>,
    Vec<Option<Node<'tree>>>,
    Vec<Option<Node<'tree>>>,
    Option<usize>,
)> {
    let if_stmt = if ancestor.kind() == "if_statement" {
        ancestor
    } else {
        ancestor.parent()?
    };
    if if_stmt.kind() != "if_statement" {
        return None;
    }
    let else_clause = named_children(if_stmt)
        .into_iter()
        .find(|child| child.kind() == "else_clause")?;
    let cons = if_stmt.child_by_field_name("consequence");
    let elifs: Vec<Node<'tree>> = named_children(if_stmt)
        .into_iter()
        .filter(|child| child.kind() == "elif_clause")
        .collect();
    let elif_bodies: Vec<Option<Node<'tree>>> = elifs
        .iter()
        .map(|clause| clause.child_by_field_name("consequence"))
        .collect();
    let else_body = else_clause.child_by_field_name("body");
    if ancestor.kind() == "else_clause" {
        return Some((if_stmt, [vec![cons], elif_bodies].concat(), Vec::new(), None));
    }
    if ancestor.kind() == "if_statement" {
        return Some((
            if_stmt,
            Vec::new(),
            [elif_bodies, vec![else_body]].concat(),
            Some(branch.end_byte()),
        ));
    }
    let index = elifs.iter().position(|clause| *clause == ancestor)?;
    Some((
        if_stmt,
        [vec![cons], elif_bodies[..index].to_vec()].concat(),
        [elif_bodies[index + 1..].to_vec(), vec![else_body]].concat(),
        Some(ancestor.end_byte()),
    ))
}

fn py_try_handler_partition<'tree>(
    try_stmt: Node<'tree>,
    ancestor: Node<'tree>,
    handlers: &[Node<'tree>],
) -> Option<(Vec<Option<Node<'tree>>>, Vec<Option<Node<'tree>>>, SkipRanges)> {
    let index = handlers.iter().position(|handler| *handler == ancestor)?;
    let mut prior = vec![try_stmt.child_by_field_name("body")];
    prior.extend(handlers[..index].iter().map(|handler| py_handler_block(*handler)));
    let rest = handlers[index + 1..]
        .iter()
        .map(|handler| py_handler_block(*handler))
        .collect();
    let trailing = handlers[index + 1..]
        .iter()
        .map(|handler| (handler.start_byte(), handler.end_byte()))
        .collect();
    Some((prior, rest, trailing))
}

fn is_os_environ_expr(
    parsed: &ParsedFile,
    node: Option<Node<'_>>,
    bindings: &HashMap<String, String>,
    allow_copy: bool,
    shadowed: &HashSet<String>,
) -> bool {
    let Some(inner) = unwrap_parens(node) else {
        return false;
    };
    if matches!(inner.kind(), "attribute" | "identifier") {
        let text = dotted_name(parsed, Some(inner));
        return !text.is_empty()
            && !shadowed.contains(text.split('.').next().unwrap_or(""))
            && qualified_callee(&text, bindings)
                .is_some_and(|qualified| matches!(qualified.as_str(), "os.environ" | "os.environb"));
    }
    if !allow_copy {
        return false;
    }
    environ_copy_children(parsed, inner, bindings)
        .into_iter()
        .any(|child| is_os_environ_expr(parsed, Some(child), bindings, true, shadowed))
}

fn splat_children(node: Node<'_>) -> Vec<Node<'_>> {
    named_children(node)
        .into_iter()
        .filter(|child| child.kind() == "dictionary_splat")
        .filter_map(py_first_non_comment)
        .collect()
}

fn unwrap_items_call<'tree>(parsed: &ParsedFile, node: Node<'tree>) -> Node<'tree> {
    let Some(inner) = unwrap_parens(Some(node)) else {
        return node;
    };
    if inner.kind() != "call" {
        return node;
    }
    let function = unwrap_parens(inner.child_by_field_name("function"));
    let arguments = inner.child_by_field_name("arguments");
    if let Some(function) = function {
        if function.kind() == "attribute"
            && parsed.text_of(function.child_by_field_name("attribute")) == Some("items")
            && arguments.is_some_and(|arguments| py_non_comment_children(arguments).is_empty())
        {
            if let Some(object) = function.child_by_field_name("object") {
                return object;
            }
        }
    }
    node
}

fn wrapped_call_targets<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
    bindings: &HashMap<String, String>,
) -> Vec<Node<'tree>> {
    if node.kind() != "call" {
        return Vec::new();
    }
    let callee = dotted_name(parsed, node.child_by_field_name("function"));
    let callee = if callee.is_empty() {
        callee_of(&parsed.text, node).to_string()
    } else {
        callee
    };
    let qualified = qualified_callee(&callee, bindings);
    if WRAPPER_CALLS.contains(&callee.as_str())
        || qualified
            .as_deref()
            .is_some_and(|qualified| WRAPPER_CALLS.contains(&qualified))
    {
        let Some(arguments) = node.child_by_field_name("arguments") else {
            return Vec::new();
        };
        let positional: Vec<Node<'_>> = positional_arguments(&py_non_comment_children(arguments))
            .into_iter()
            .filter(|argument| argument.kind() != "dictionary_splat")
            .collect();
        let allow_multi = callee == "copy.deepcopy" || qualified.as_deref() == Some("copy.deepcopy");
        let mut first: Vec<Node<'_>> = if positional.len() == 1 || (allow_multi && !positional.is_empty()) {
            vec![unwrap_items_call(parsed, positional[0])]
        } else {
            Vec::new()
        };
        first.extend(splat_children(arguments));
        return first;
    }
    if let Some(function) = unwrap_parens(node.child_by_field_name("function")) {
        if function.kind() == "attribute" && parsed.text_of(function.child_by_field_name("attribute")) == Some("copy") {
            let arguments = node.child_by_field_name("arguments");
            if arguments.is_some_and(|arguments| py_non_comment_children(arguments).is_empty()) {
                if let Some(object) = function.child_by_field_name("object") {
                    return vec![object];
                }
            }
        }
    }
    Vec::new()
}

fn environ_copy_children<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
    bindings: &HashMap<String, String>,
) -> Vec<Node<'tree>> {
    if node.kind() == "dictionary" {
        return splat_children(node);
    }
    if node.kind() == "dictionary_comprehension" {
        return named_children(node)
            .into_iter()
            .filter(|child| child.kind() == "for_in_clause")
            .filter_map(|child| child.child_by_field_name("right"))
            .map(|right| unwrap_items_call(parsed, right))
            .collect();
    }
    if node.kind() == "binary_operator" && parsed.text_of(node.child_by_field_name("operator")) == Some("|") {
        return [node.child_by_field_name("left"), node.child_by_field_name("right")]
            .into_iter()
            .flatten()
            .collect();
    }
    wrapped_call_targets(parsed, node, bindings)
}

fn composite_children<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
    bindings: &HashMap<String, String>,
) -> Vec<Node<'tree>> {
    let copies = environ_copy_children(parsed, node, bindings);
    if !copies.is_empty() {
        return copies;
    }
    if node.kind() == "assignment" {
        return node.child_by_field_name("right").into_iter().collect();
    }
    if node.kind() == "named_expression" {
        return node.child_by_field_name("value").into_iter().collect();
    }
    if node.kind() == "boolean_operator" && parsed.text_of(node.child_by_field_name("operator")) == Some("or") {
        return [node.child_by_field_name("left"), node.child_by_field_name("right")]
            .into_iter()
            .flatten()
            .collect();
    }
    if node.kind() == "conditional_expression" {
        let parts = py_non_comment_children(node);
        if parts.len() >= 3 {
            return vec![parts[0], parts[2]];
        }
    }
    Vec::new()
}

fn is_env_source_expr(
    parsed: &ParsedFile,
    node: Option<Node<'_>>,
    bindings: &HashMap<String, String>,
    active: &HashSet<String>,
    has_os: bool,
    shadowed: &HashSet<String>,
) -> bool {
    let Some(inner) = unwrap_parens(node) else {
        return false;
    };
    if inner.kind() == "identifier" && active.contains(parsed.node_text(inner)) {
        return true;
    }
    if has_os && is_os_environ_expr(parsed, Some(inner), bindings, true, shadowed) {
        return true;
    }
    composite_children(parsed, inner, bindings)
        .into_iter()
        .any(|child| is_env_source_expr(parsed, Some(child), bindings, active, has_os, shadowed))
}

fn assignment_target_and_rhs<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
) -> (Option<Node<'tree>>, Option<Node<'tree>>, bool) {
    let is_aug = node.kind() == "augmented_assignment";
    if is_aug && parsed.text_of(node.child_by_field_name("operator")) != Some("|=") {
        return (None, None, is_aug);
    }
    let (left_field, right_field) = if node.kind() == "named_expression" {
        ("name", "value")
    } else {
        ("left", "right")
    };
    (
        node.child_by_field_name(left_field),
        node.child_by_field_name(right_field),
        is_aug,
    )
}

fn update_call_target_and_sources<'tree>(parsed: &ParsedFile, node: Node<'tree>) -> (Option<String>, Vec<Node<'tree>>) {
    let Some(function) = unwrap_parens(node.child_by_field_name("function")) else {
        return (None, Vec::new());
    };
    if function.kind() != "attribute" || parsed.text_of(function.child_by_field_name("attribute")) != Some("update") {
        return (None, Vec::new());
    }
    let object = unwrap_parens(function.child_by_field_name("object"));
    let arguments = node.child_by_field_name("arguments");
    let (Some(object), Some(arguments)) = (object, arguments) else {
        return (None, Vec::new());
    };
    if object.kind() != "identifier" {
        return (None, Vec::new());
    }
    let positional: Vec<Node<'tree>> = positional_arguments(&py_non_comment_children(arguments))
        .into_iter()
        .filter(|argument| argument.kind() != "dictionary_splat")
        .collect();
    let mut sources = positional;
    sources.extend(splat_children(arguments));
    (Some(parsed.node_text(object).to_string()), sources)
}

fn first_key_arg<'tree>(parsed: &ParsedFile, args: Node<'tree>) -> Option<Node<'tree>> {
    let children = py_non_comment_children(args);
    let positional = positional_arguments(&children);
    positional
        .first()
        .copied()
        .or_else(|| keyword_values(&parsed.text, &children).get("key").copied())
}

fn is_within(qualified: Option<&str>, modules: &[&str]) -> bool {
    qualified.is_some_and(|qualified| {
        modules
            .iter()
            .any(|module| qualified == *module || qualified.starts_with(&format!("{module}.")))
    })
}

fn plain_import_pair(parsed: &ParsedFile, child: Node<'_>) -> Option<(String, String)> {
    if child.kind() == "dotted_name" {
        let name = parsed.node_text(child);
        let head = name.split('.').next().unwrap_or("");
        return (!name.is_empty()).then(|| (head.to_string(), head.to_string()));
    }
    if child.kind() == "aliased_import" {
        let target = parsed.text_of(child.child_by_field_name("name"))?;
        let alias = parsed.text_of(child.child_by_field_name("alias"))?;
        return Some((alias.to_string(), target.to_string()));
    }
    None
}

fn plain_import_entries(parsed: &ParsedFile, statement: Node<'_>) -> Vec<(String, String)> {
    named_children(statement)
        .into_iter()
        .filter_map(|child| plain_import_pair(parsed, child))
        .collect()
}

fn from_import_entries(parsed: &ParsedFile, statement: Node<'_>) -> Vec<(String, String)> {
    let Some(module) = statement.child_by_field_name("module_name") else {
        return Vec::new();
    };
    let module_text = parsed.node_text(module);
    if module_text.is_empty() {
        return Vec::new();
    }
    let prefix = if module_text.ends_with('.') {
        module_text.to_string()
    } else {
        format!("{module_text}.")
    };
    let mut entries = Vec::new();
    for entry in parsed.child_nodes_by_field(statement, "name") {
        let original = entry.child_by_field_name("name").map_or(entry, |name| name);
        let local = entry.child_by_field_name("alias").map_or(original, |alias| alias);
        entries.push((
            parsed.node_text(local).to_string(),
            format!("{prefix}{}", parsed.node_text(original)),
        ));
    }
    entries
}

fn import_statement_entries(parsed: &ParsedFile, statement: Node<'_>) -> Vec<(String, String)> {
    if statement.kind() == "import_statement" {
        plain_import_entries(parsed, statement)
    } else {
        from_import_entries(parsed, statement)
    }
}

fn split_local_import_targets(parsed: &ParsedFile, statement: Node<'_>) -> (HashSet<String>, HashSet<String>) {
    let entries = import_statement_entries(parsed, statement);
    let mut proven = HashSet::new();
    let mut cleared = HashSet::new();
    for (name, target) in entries {
        if target == "os.environ" || target == "os.environb" {
            proven.insert(name);
        } else {
            cleared.insert(name);
        }
    }
    (cleared, proven)
}

fn scoped_import_bindings(parsed: &ParsedFile) -> (HashMap<String, String>, HashMap<usize, HashMap<String, String>>) {
    let mut module_bindings = HashMap::new();
    let mut local_bindings: HashMap<usize, HashMap<String, String>> = HashMap::new();
    for statement in parsed.nodes_of(&["import_statement", "import_from_statement"]) {
        let entries = import_statement_entries(parsed, statement);
        if entries.is_empty() {
            continue;
        }
        let owner = ancestors(statement)
            .into_iter()
            .find(|scope| IMPORT_OWNERS.contains(&scope.kind()));
        match owner {
            None => module_bindings.extend(entries),
            Some(owner) if owner.kind() != "class_definition" => {
                local_bindings.entry(owner.id()).or_default().extend(entries);
            }
            Some(_) => {}
        }
    }
    (module_bindings, local_bindings)
}

fn bindings_at<'a>(
    node: Node<'_>,
    module_bindings: &'a HashMap<String, String>,
    local_bindings: &'a HashMap<usize, HashMap<String, String>>,
) -> std::borrow::Cow<'a, HashMap<String, String>> {
    if local_bindings.is_empty() {
        return std::borrow::Cow::Borrowed(module_bindings);
    }
    let chain_scopes: Vec<usize> = ancestors(node)
        .into_iter()
        .filter(|scope| PY_FN_KINDS.contains(&scope.kind()) && local_bindings.contains_key(&scope.id()))
        .map(|scope| scope.id())
        .collect();
    if chain_scopes.is_empty() {
        return std::borrow::Cow::Borrowed(module_bindings);
    }
    let mut merged = module_bindings.clone();
    for scope_id in chain_scopes.into_iter().rev() {
        merged.extend(local_bindings[&scope_id].clone());
    }
    std::borrow::Cow::Owned(merged)
}

fn string_literal_value(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if !is_constant_string(node) {
        return None;
    }
    if node.kind() == "concatenated_string" {
        let parts: Vec<Option<String>> = py_non_comment_children(node)
            .into_iter()
            .map(|child| string_literal_value(parsed, child))
            .collect();
        if parts.iter().all(Option::is_some) {
            return Some(parts.into_iter().flatten().collect());
        }
        return None;
    }
    Some(
        named_children(node)
            .into_iter()
            .filter(|child| child.kind() == "string_content")
            .map(|child| parsed.node_text(child))
            .collect(),
    )
}

fn module_string_constants(parsed: &ParsedFile) -> HashMap<String, Node<'_>> {
    let mut constants: HashMap<String, Node<'_>> = HashMap::new();
    for statement in module_statements(parsed.root()) {
        if statement.kind() != "assignment" {
            continue;
        }
        let Some(name) = parsed.text_of(statement.child_by_field_name("left")) else {
            continue;
        };
        let Some(value) = statement.child_by_field_name("right") else {
            continue;
        };
        if is_constant_string(value) {
            constants.insert(name.to_string(), value);
        } else {
            constants.remove(name);
        }
    }
    constants
}

fn resolved_constant_key(
    parsed: &ParsedFile,
    key: Option<Node<'_>>,
    constants: &HashMap<String, Node<'_>>,
) -> Option<String> {
    let unwrapped = unwrap_parens(key)?;
    let literal = if unwrapped.kind() == "identifier" {
        constants.get(parsed.node_text(unwrapped)).copied()
    } else {
        Some(unwrapped)
    }?;
    string_literal_value(parsed, literal)
}

fn defines_settings_class(parsed: &ParsedFile, bindings: &HashMap<String, String>) -> bool {
    let mut classes: HashMap<String, Vec<String>> = HashMap::new();
    for node in parsed.nodes_of(&["class_definition"]) {
        let bases = node
            .child_by_field_name("superclasses")
            .map(named_children)
            .unwrap_or_default();
        classes.insert(
            parsed
                .text_of(node.child_by_field_name("name"))
                .unwrap_or("")
                .to_string(),
            bases
                .into_iter()
                .map(|base| parsed.node_text(base).to_string())
                .collect(),
        );
    }
    let mut settings: HashSet<String> = classes
        .iter()
        .filter(|(_, bases)| {
            bases
                .iter()
                .any(|base| is_within(qualified_callee(base, bindings).as_deref(), SETTINGS_BASES))
        })
        .map(|(name, _)| name.clone())
        .collect();
    let mut pending: HashSet<String> = classes
        .keys()
        .filter(|name| !settings.contains(*name))
        .cloned()
        .collect();
    loop {
        let subclasses: HashSet<String> = pending
            .iter()
            .filter(|name| {
                classes
                    .get(*name)
                    .is_some_and(|bases| bases.iter().any(|base| settings.contains(base)))
            })
            .cloned()
            .collect();
        if subclasses.is_empty() {
            return !settings.is_empty();
        }
        settings.extend(subclasses.iter().cloned());
        for name in &subclasses {
            pending.remove(name);
        }
    }
}

pub struct PyBodyContext<'a, 'tree> {
    pub parsed: &'a ParsedFile,
    pub body: Node<'tree>,
    pub bindings: &'a HashMap<String, String>,
    pub has_os: bool,
    pub events: EnvEvents<'tree>,
    pub declared: HashSet<String>,
    pub outer: (HashMap<String, i32>, HashSet<String>),
    pub nonlocal_names: HashSet<String>,
}

impl PyBodyContext<'_, '_> {
    fn mark_local(&mut self, name: &str) {
        if !self.nonlocal_names.contains(name) {
            self.declared.insert(name.to_string());
        }
    }
}

fn branch_clears_or_terminates(entries: &[TimelineEntry<i32>], branch: Option<Node<'_>>) -> bool {
    let Some(branch) = branch else {
        return false;
    };
    py_block_terminates(Some(branch)) || branch_ends_cleared(entries, branch.start_byte(), branch.end_byte(), ENV_NONE)
}

fn exhaustive_if_parent<'tree>(
    ancestor: Node<'tree>,
    branch: Node<'tree>,
    events: &EnvEvents<'_>,
    name: &str,
) -> Option<(Node<'tree>, SkipRanges)> {
    let (if_stmt, prior, rest, skip_start) = py_if_branch_partition(ancestor, branch)?;
    let prior_clear = prior
        .into_iter()
        .all(|branch| branch_clears_or_terminates(events.get(name).map(Vec::as_slice).unwrap_or(&[]), branch));
    if prior_clear && rest.into_iter().all(py_block_terminates) {
        return Some((
            if_stmt,
            skip_start.map_or_else(Vec::new, |start| vec![(start, if_stmt.end_byte())]),
        ));
    }
    None
}

fn exhaustive_try_parent<'tree>(
    _parsed: &ParsedFile,
    ancestor: Node<'tree>,
    events: &EnvEvents<'_>,
    name: &str,
) -> Option<(Node<'tree>, SkipRanges)> {
    let try_stmt = if ancestor.kind() == "try_statement" {
        ancestor
    } else {
        ancestor.parent()?
    };
    if try_stmt.kind() != "try_statement" || py_finally_has_jump(try_stmt) {
        return None;
    }
    let handlers: Vec<Node<'_>> = named_children(try_stmt)
        .into_iter()
        .filter(|child| matches!(child.kind(), "except_clause" | "except_group_clause"))
        .collect();
    if ancestor.kind() == "try_statement" {
        if handlers
            .into_iter()
            .all(|handler| py_block_terminates(py_handler_block(handler)))
        {
            return Some((try_stmt, py_try_skips(try_stmt, true)));
        }
        return None;
    }
    if ancestor.kind() == "else_clause" {
        let ok = handlers.into_iter().all(|handler| {
            branch_clears_or_terminates(
                events.get(name).map(Vec::as_slice).unwrap_or(&[]),
                py_handler_block(handler),
            )
        });
        return ok.then(|| (try_stmt, py_try_skips(try_stmt, false)));
    }
    let (prior, rest, trailing) = py_try_handler_partition(try_stmt, ancestor, &handlers)?;
    let prior_clear = prior
        .into_iter()
        .all(|branch| branch_clears_or_terminates(events.get(name).map(Vec::as_slice).unwrap_or(&[]), branch));
    if prior_clear && rest.into_iter().all(py_block_terminates) {
        let mut skips = trailing;
        skips.extend(py_try_skips(try_stmt, false));
        return Some((try_stmt, skips));
    }
    None
}

fn is_exhaustive_branch<'tree>(
    parsed: &ParsedFile,
    ancestor: Node<'tree>,
    branch: Node<'tree>,
    events: &EnvEvents<'_>,
    name: &str,
) -> Option<(Node<'tree>, SkipRanges)> {
    if matches!(ancestor.kind(), "if_statement" | "elif_clause")
        || (ancestor.kind() == "else_clause" && ancestor.parent().is_some_and(|parent| parent.kind() == "if_statement"))
    {
        return exhaustive_if_parent(ancestor, branch, events, name);
    }
    if matches!(
        ancestor.kind(),
        "try_statement" | "else_clause" | "except_clause" | "except_group_clause"
    ) {
        return exhaustive_try_parent(parsed, ancestor, events, name);
    }
    None
}

fn clear_window_and_cap(
    ctx: &PyBodyContext<'_, '_>,
    node: Node<'_>,
    name: &str,
) -> (ExpiryRange, SkipRanges, ExpiryRange) {
    let mut current = node;
    let mut cap_range: ExpiryRange = None;
    let mut skips: Vec<(usize, usize)> = Vec::new();
    for ancestor in ancestors(node) {
        if ancestor == ctx.body || PY_FN_KINDS.contains(&ancestor.kind()) {
            return (None, skips, cap_range);
        }
        let Some(branch) = py_branch_node(ancestor, current.start_byte()) else {
            continue;
        };
        let branch_range = (branch.start_byte(), branch.end_byte());
        if py_can_cap_branch(ancestor, branch, node.start_byte(), ctx.body) {
            cap_range = Some(branch_range);
        }
        if let Some((promoted, extra_skips)) = is_exhaustive_branch(ctx.parsed, ancestor, branch, &ctx.events, name) {
            current = promoted;
            skips.extend(extra_skips);
            continue;
        }
        if ancestor.kind() == "try_statement" {
            if let Some((window, extra)) = py_try_body_clear_window(ancestor, current.start_byte()) {
                skips.extend(extra);
                return (Some(window), skips, cap_range);
            }
        }
        return (Some(branch_range), skips, cap_range);
    }
    (None, skips, cap_range)
}

fn record_py_clears(
    ctx: &mut PyBodyContext<'_, '_>,
    node: Node<'_>,
    names: &HashSet<String>,
    start_byte: usize,
    mark_declared: bool,
) {
    for bound in names.iter().filter(|name| !name.is_empty()) {
        if mark_declared {
            ctx.mark_local(bound);
        }
        let (expiry, skips, cap_range) = clear_window_and_cap(ctx, node, bound);
        if let Some(entries) = ctx.events.get(bound).cloned() {
            let capped = cap_branch_entries(&entries, cap_range, start_byte);
            ctx.events.insert(bound.clone(), capped);
        }
        ctx.events
            .entry(bound.clone())
            .or_default()
            .push((start_byte, expiry, skips, ENV_NONE));
    }
}

fn eval_rhs_in_scope(ctx: &PyBodyContext<'_, '_>, node: Node<'_>, right: Node<'_>) -> i32 {
    let (outer_levels, outer_shadowed) = (&ctx.outer.0, &ctx.outer.1);
    let blocked = block_shadowed_names(ctx.parsed, node, true);
    let mut local_raw: HashMap<String, i32> = HashMap::new();
    for (variable, entries) in &ctx.events {
        local_raw.insert(variable.clone(), latest_entry_before(entries, right.end_byte(), -1));
    }
    let local_levels: HashMap<String, i32> = local_raw
        .iter()
        .filter(|(_, level)| **level > ENV_NONE)
        .map(|(variable, level)| (variable.clone(), *level))
        .collect();
    let mut cleared: HashSet<String> = local_raw
        .iter()
        .filter(|(_, level)| **level == ENV_NONE)
        .map(|(variable, _)| variable.clone())
        .collect();
    cleared.extend(ctx.declared.iter().cloned());
    let mut merged: HashMap<String, i32> = outer_levels
        .iter()
        .filter(|(variable, _)| !cleared.contains(*variable))
        .map(|(variable, level)| (variable.clone(), *level))
        .collect();
    merged.extend(local_levels);
    let levels: HashMap<String, i32> = merged
        .into_iter()
        .filter(|(variable, _)| !blocked.contains(variable))
        .collect();
    let mut shadowed = outer_shadowed.clone();
    shadowed.extend(blocked);
    shadowed.extend(cleared);
    let proven: HashSet<String> = levels
        .iter()
        .filter(|(_, level)| **level == ENV_PROVEN)
        .map(|(variable, _)| variable.clone())
        .collect();
    if is_env_source_expr(ctx.parsed, Some(right), ctx.bindings, &proven, ctx.has_os, &shadowed) {
        return ENV_PROVEN;
    }
    let active: HashSet<String> = levels.keys().cloned().collect();
    if is_env_source_expr(ctx.parsed, Some(right), ctx.bindings, &active, ctx.has_os, &shadowed) {
        return ENV_INFERRED;
    }
    ENV_NONE
}

fn record_py_env_level(ctx: &mut PyBodyContext<'_, '_>, node: Node<'_>, name: &str, level: i32) {
    let (expiry, skips) = py_branch_info(node, ctx.body);
    ctx.events
        .entry(name.to_string())
        .or_default()
        .push((node.end_byte(), expiry, skips, level));
}

fn record_py_update_call(ctx: &mut PyBodyContext<'_, '_>, node: Node<'_>) {
    let (name, sources) = update_call_target_and_sources(ctx.parsed, node);
    let Some(name) = name else {
        return;
    };
    if sources.is_empty() {
        return;
    }
    let level = sources
        .into_iter()
        .map(|source| eval_rhs_in_scope(ctx, node, source))
        .max()
        .unwrap_or(ENV_NONE);
    if level > ENV_NONE {
        record_py_env_level(ctx, node, &name, level);
    }
}

fn record_py_assignment(ctx: &mut PyBodyContext<'_, '_>, node: Node<'_>) {
    let (left, right, is_aug) = assignment_target_and_rhs(ctx.parsed, node);
    let Some(left) = left else {
        return;
    };
    if left.kind() != "identifier" {
        if !is_aug {
            let names = binding_identifiers(ctx.parsed, Some(left));
            record_py_clears(ctx, node, &names, node.end_byte(), true);
        }
        return;
    }
    let name = ctx.parsed.node_text(left).to_string();
    if name.is_empty() {
        return;
    }
    let Some(right) = right else {
        ctx.mark_local(&name);
        return;
    };
    let level = eval_rhs_in_scope(ctx, node, right);
    if is_aug && level == ENV_NONE {
        return;
    }
    ctx.mark_local(&name);
    if level == ENV_NONE {
        record_py_clears(ctx, node, &[name].into_iter().collect(), node.end_byte(), true);
        return;
    }
    record_py_env_level(ctx, node, &name, level);
}

fn record_for_header_clears(ctx: &mut PyBodyContext<'_, '_>, node: Node<'_>) {
    let left = node.child_by_field_name("left");
    let body = node.child_by_field_name("body");
    let start = body.map_or(node.start_byte(), |body| body.start_byte());
    for bound in binding_identifiers(ctx.parsed, left) {
        let is_proven = if let Some(entries) = ctx.events.get(&bound) {
            latest_entry_before(entries, node.start_byte(), ENV_NONE) == ENV_PROVEN
        } else {
            !ctx.declared.contains(&bound) && ctx.outer.0.get(&bound).copied().unwrap_or(ENV_NONE) == ENV_PROVEN
        };
        if body.is_some() && is_proven {
            ctx.mark_local(&bound);
            ctx.events.entry(bound).or_default().push((
                start,
                body.map(|body| (body.start_byte(), body.end_byte())),
                Vec::new(),
                ENV_NONE,
            ));
        } else {
            record_py_clears(ctx, node, &[bound].into_iter().collect(), start, true);
        }
    }
}

fn record_non_assignment(ctx: &mut PyBodyContext<'_, '_>, node: Node<'_>) {
    if node.kind() == "for_statement" {
        record_for_header_clears(ctx, node);
        return;
    }
    if node.kind() == "with_statement" {
        let inner = node.child_by_field_name("body");
        let names = with_bound_names(ctx.parsed, node);
        record_py_clears(
            ctx,
            node,
            &names,
            inner.map_or(node.start_byte(), |inner| inner.start_byte()),
            true,
        );
        return;
    }
    if matches!(node.kind(), "import_statement" | "import_from_statement") && ctx.body.kind() != "module" {
        let (cleared, proven) = split_local_import_targets(ctx.parsed, node);
        record_py_clears(ctx, node, &cleared, node.end_byte(), false);
        for name in proven {
            record_py_env_level(ctx, node, &name, ENV_PROVEN);
        }
        return;
    }
    if matches!(node.kind(), "function_definition" | "class_definition") {
        if let Some(name) = ctx.parsed.text_of(node.child_by_field_name("name")) {
            let name = name.to_string();
            record_py_clears(ctx, node, &[name].into_iter().collect(), node.start_byte(), true);
        }
    }
}

fn record_body_assignments(ctx: &mut PyBodyContext<'_, '_>) {
    let mut nodes = owned_nodes(ctx.body, STOP_SCOPES);
    nodes.retain(|node| BODY_EVENT_KINDS.contains(&node.kind()));
    nodes.sort_by_key(|node| py_event_order(*node));
    for node in nodes {
        if matches!(node.kind(), "assignment" | "augmented_assignment" | "named_expression") {
            record_py_assignment(ctx, node);
        } else if node.kind() == "call" {
            record_py_update_call(ctx, node);
        } else {
            record_non_assignment(ctx, node);
        }
    }
}

fn merge_scope_levels(
    node: Node<'_>,
    events: &EnvEvents<'_>,
    declared: &HashSet<String>,
    levels: &mut HashMap<String, i32>,
    shadowed: &mut HashSet<String>,
    seen: &mut HashSet<String>,
    is_module: bool,
) {
    let mut variables: Vec<String> = declared.iter().cloned().collect();
    for variable in events.keys() {
        if !declared.contains(variable) {
            variables.push(variable.clone());
        }
    }
    variables.sort();
    for variable in variables {
        if seen.contains(&variable) {
            continue;
        }
        let level = events
            .get(&variable)
            .map_or(-1, |entries| latest_entry_before(entries, node.start_byte(), -1));
        if level > ENV_NONE {
            seen.insert(variable.clone());
            levels.insert(variable, level);
        } else if declared.contains(&variable) && (!is_module || level == ENV_NONE) {
            seen.insert(variable.clone());
            shadowed.insert(variable);
        } else if level == ENV_NONE {
            seen.insert(variable);
        }
    }
}

fn collect_scope_levels(
    parsed: &ParsedFile,
    node: Node<'_>,
    scopes: &EnvScopes<'_>,
) -> (HashMap<String, i32>, HashSet<String>) {
    let mut levels = HashMap::new();
    let mut shadowed = block_shadowed_names(parsed, node, false);
    let mut seen = shadowed.clone();
    for scope in ancestors(node) {
        if !PY_SCOPE_KINDS.contains(&scope.kind()) {
            continue;
        }
        if scope.kind() == "function_definition" && parsed.function_name(scope).starts_with("pytest_") {
            return (HashMap::new(), HashSet::new());
        }
        let (events, declared) = scopes.get(&scope.id()).cloned().unwrap_or_default();
        merge_scope_levels(
            node,
            &events,
            &declared,
            &mut levels,
            &mut shadowed,
            &mut seen,
            scope.kind() == "module",
        );
    }
    (levels, shadowed)
}

fn seed_fn_params<'tree>(
    parsed: &ParsedFile,
    function: Node<'tree>,
    bindings: &HashMap<String, String>,
    outer: &(HashMap<String, i32>, HashSet<String>),
    has_os: bool,
) -> (EnvEvents<'tree>, HashSet<String>) {
    let mut events: EnvEvents<'_> = HashMap::new();
    let mut declared = HashSet::new();
    let params = function.child_by_field_name("parameters");
    let infos: Vec<(Option<String>, Option<String>, Option<Node<'_>>)> = params
        .map(named_children)
        .unwrap_or_default()
        .into_iter()
        .map(|param| param_info(parsed, param))
        .collect();
    let is_wsgi = infos
        .iter()
        .any(|(name, _, _)| name.as_deref() == Some("start_response"));
    let is_lambda = function.kind() == "lambda";
    let outer_proven: HashSet<String> = outer
        .0
        .iter()
        .filter(|(_, level)| **level == ENV_PROVEN)
        .map(|(variable, _)| variable.clone())
        .collect();
    let mut import_shadowed = outer.1.clone();
    import_shadowed.extend(outer.0.keys().cloned());
    for (name, annotation, default) in infos {
        let Some(name) = name else {
            continue;
        };
        declared.insert(name.clone());
        if annotation.is_none() && is_non_mapping_literal(parsed, default) {
            continue;
        }
        let default_is_env = is_env_source_expr(parsed, default, bindings, &outer_proven, has_os, &import_shadowed);
        let level = param_env_level(&name, annotation.as_deref(), default_is_env, is_lambda, is_wsgi);
        if level > ENV_NONE {
            events.insert(name, vec![(0usize, None, Vec::new(), level)]);
        }
    }
    (events, declared)
}

pub fn build_python_scopes<'a>(
    parsed: &'a ParsedFile,
    module_bindings: &HashMap<String, String>,
    local_bindings: &HashMap<usize, HashMap<String, String>>,
    has_os: bool,
) -> EnvScopes<'a> {
    let mut scopes: EnvScopes<'_> = HashMap::new();
    {
        let mut ctx = PyBodyContext {
            parsed,
            body: parsed.root(),
            bindings: module_bindings,
            has_os,
            events: HashMap::new(),
            declared: HashSet::new(),
            outer: (HashMap::new(), HashSet::new()),
            nonlocal_names: HashSet::new(),
        };
        record_body_assignments(&mut ctx);
        scopes.insert(parsed.root().id(), (ctx.events, ctx.declared));
    }
    let mut functions = parsed.nodes_of(PY_FN_KINDS);
    functions.sort_by_key(|function| function.start_byte());
    for function in functions {
        if function.kind() == "function_definition" && parsed.function_name(function).starts_with("pytest_") {
            continue;
        }
        let outer = collect_scope_levels(parsed, function, &scopes);
        let outer_bindings = bindings_at(function, module_bindings, local_bindings);
        let (mut events, declared) = seed_fn_params(parsed, function, &outer_bindings, &outer, has_os);
        let body = function.child_by_field_name("body");
        if let Some(body) = body {
            if function.kind() != "lambda" {
                let fn_bindings = bindings_at(body, module_bindings, local_bindings);
                let nonlocals = outer_declared_names(parsed, body);
                let mut ctx = PyBodyContext {
                    parsed,
                    body,
                    bindings: &fn_bindings,
                    has_os,
                    events: std::mem::take(&mut events),
                    declared,
                    outer,
                    nonlocal_names: nonlocals,
                };
                record_body_assignments(&mut ctx);
                scopes.insert(function.id(), (ctx.events, ctx.declared));
                continue;
            }
        }
        scopes.insert(function.id(), (events, declared));
    }
    scopes
}

pub fn has_any_env_vars(scopes: &EnvScopes<'_>) -> bool {
    scopes.values().any(|(events, _)| {
        events
            .values()
            .any(|entries| entries.iter().any(|(_, _, _, level)| *level > ENV_NONE))
    })
}

pub fn env_state_at(
    parsed: &ParsedFile,
    node: Node<'_>,
    scopes: &EnvScopes<'_>,
) -> (HashSet<String>, HashSet<String>, HashSet<String>) {
    if is_in_pytest_hook(parsed, node) {
        return (HashSet::new(), HashSet::new(), HashSet::new());
    }
    let (levels, shadowed) = collect_scope_levels(parsed, node, scopes);
    let active: HashSet<String> = levels.keys().cloned().collect();
    let proven: HashSet<String> = levels
        .iter()
        .filter(|(_, level)| **level == ENV_PROVEN)
        .map(|(variable, _)| variable.clone())
        .collect();
    let mut all_shadowed = shadowed;
    all_shadowed.extend(active.iter().cloned());
    (active, proven, all_shadowed)
}

fn is_written_subscript(node: Node<'_>) -> bool {
    let mut current = node;
    loop {
        let Some(parent) = current.parent() else {
            return false;
        };
        if WRITE_CONTAINERS.contains(&parent.kind()) {
            current = parent;
            continue;
        }
        let field = match parent.kind() {
            "assignment" | "augmented_assignment" => Some("left"),
            _ => None,
        };
        return field
            .and_then(|field| parent.child_by_field_name(field))
            .is_some_and(|target| target == current)
            || parent.kind() == "delete_statement";
    }
}

fn unwrap_keys_view<'tree>(parsed: &ParsedFile, subject: Node<'tree>) -> Node<'tree> {
    let subject = unwrap_parens(Some(subject)).unwrap_or(subject);
    if subject.kind() != "call" {
        return subject;
    }
    let function = unwrap_parens(subject.child_by_field_name("function"));
    let args = subject.child_by_field_name("arguments");
    if let Some(function) = function {
        if function.kind() == "attribute"
            && parsed.text_of(function.child_by_field_name("attribute")) == Some("keys")
            && args.is_some_and(|args| py_non_comment_children(args).is_empty())
        {
            if let Some(object) = function.child_by_field_name("object") {
                return object;
            }
        }
    }
    subject
}

fn membership_subject_and_key<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
) -> (Option<Node<'tree>>, Option<Node<'tree>>) {
    let operands = py_non_comment_children(node);
    let has_membership = (0..node.child_count()).any(|index| {
        node.child(index)
            .is_some_and(|child| matches!(child.kind(), "in" | "not in"))
    });
    if operands.len() != 2 || !has_membership {
        return (None, None);
    }
    (Some(unwrap_keys_view(parsed, operands[1])), Some(operands[0]))
}

fn read_subject_and_key<'tree>(
    parsed: &ParsedFile,
    node: Node<'tree>,
    bindings: &HashMap<String, String>,
    shadowed: &HashSet<String>,
) -> (Option<Node<'tree>>, Option<Node<'tree>>, bool) {
    if node.kind() == "comparison_operator" {
        let (subject, key) = membership_subject_and_key(parsed, node);
        return (subject, key, false);
    }
    if node.kind() == "subscript" {
        if is_written_subscript(node) {
            return (None, None, false);
        }
        return (
            node.child_by_field_name("value"),
            node.child_by_field_name("subscript"),
            false,
        );
    }
    let function = unwrap_parens(node.child_by_field_name("function"));
    let callee = function
        .filter(|function| !dotted_name(parsed, Some(*function)).is_empty())
        .map_or_else(
            || callee_of(&parsed.text, node).to_string(),
            |function| dotted_name(parsed, Some(function)),
        );
    let Some(args) = node.child_by_field_name("arguments") else {
        return (None, None, false);
    };
    let is_discarded = node
        .parent()
        .is_some_and(|parent| matches!(parent.kind(), "expression_statement" | "block" | "module"));
    let qualified = if shadowed.contains(callee.split('.').next().unwrap_or("")) {
        None
    } else {
        qualified_callee(&callee, bindings)
    };
    if let Some(qualified) = qualified {
        if ENVIRONMENT_CALLS.contains(&qualified.as_str()) {
            if is_discarded && DISCARDABLE_ENV_CALLS.contains(&qualified.as_str()) {
                return (None, None, false);
            }
            return (None, first_key_arg(parsed, args), true);
        }
    }
    let attribute = function.and_then(|function| {
        (function.kind() == "attribute")
            .then(|| parsed.text_of(function.child_by_field_name("attribute")))
            .flatten()
    });
    if let Some(attribute) = attribute {
        if matches!(attribute, "get" | "pop" | "setdefault")
            && !(is_discarded && matches!(attribute, "pop" | "setdefault"))
        {
            let object = function.and_then(|function| function.child_by_field_name("object"));
            return (object, first_key_arg(parsed, args), false);
        }
    }
    (None, None, false)
}

fn resolved_py_key(
    parsed: &ParsedFile,
    node: Node<'_>,
    key_node: Option<Node<'_>>,
    constants: &HashMap<String, Node<'_>>,
    scopes: &EnvScopes<'_>,
) -> Option<String> {
    let key_ident = unwrap_parens(key_node);
    let declared_by_scope: HashMap<usize, HashSet<String>> = scopes
        .iter()
        .map(|(scope_id, (_, declared))| (*scope_id, declared.clone()))
        .collect();
    let local_shadowed = key_ident
        .filter(|ident| ident.kind() == "identifier")
        .is_some_and(|ident| is_locally_shadowed(parsed, node, parsed.node_text(ident), &declared_by_scope));
    let empty = HashMap::new();
    resolved_constant_key(parsed, key_node, if local_shadowed { &empty } else { constants })
}

fn node_read_line(
    parsed: &ParsedFile,
    node: Node<'_>,
    bindings: &HashMap<String, String>,
    constants: &HashMap<String, Node<'_>>,
    scopes: &EnvScopes<'_>,
    has_os: bool,
    has_env_vars: bool,
) -> Option<usize> {
    let (active, proven, shadowed) = env_state_at(parsed, node, scopes);
    let (subject, key_node, is_direct_call) = read_subject_and_key(parsed, node, bindings, &shadowed);
    let key = resolved_py_key(parsed, node, key_node, constants, scopes)?;
    if (has_os && is_direct_call)
        || subject
            .is_some_and(|subject| is_env_source_expr(parsed, Some(subject), bindings, &proven, has_os, &shadowed))
    {
        return is_app_setting(&key).then(|| line_of(node));
    }
    if (has_env_vars || has_os)
        && subject.is_some()
        && is_upper_app_setting(&key, true)
        && subject
            .is_some_and(|subject| is_env_source_expr(parsed, Some(subject), bindings, &active, has_os, &shadowed))
    {
        return Some(line_of(node));
    }
    None
}

fn any_os_binding(
    module_bindings: &HashMap<String, String>,
    local_bindings: &HashMap<usize, HashMap<String, String>>,
) -> bool {
    module_bindings
        .values()
        .chain(local_bindings.values().flat_map(HashMap::values))
        .any(|value| value == "os" || value.starts_with("os."))
}

fn is_exempt_forward(callee: &str, qualified: Option<&str>, shadowed: &HashSet<String>) -> bool {
    let head = callee.split('.').next().unwrap_or("");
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

fn passes_env_value(
    parsed: &ParsedFile,
    values: &[Option<Node<'_>>],
    bindings: &HashMap<String, String>,
    proven: &HashSet<String>,
    shadowed: &HashSet<String>,
    has_os: bool,
) -> bool {
    values
        .iter()
        .any(|value| is_env_source_expr(parsed, *value, bindings, proven, has_os, shadowed))
}

fn forwarded_environ_lines(
    parsed: &ParsedFile,
    module_bindings: &HashMap<String, String>,
    local_bindings: &HashMap<usize, HashMap<String, String>>,
    scopes: &EnvScopes<'_>,
    has_os: bool,
) -> Vec<usize> {
    let mut lines = Vec::new();
    for call in parsed.nodes_of(&["call"]) {
        if is_in_pytest_hook(parsed, call) {
            continue;
        }
        let function = unwrap_parens(call.child_by_field_name("function"));
        let callee = function
            .filter(|function| !dotted_name(parsed, Some(*function)).is_empty())
            .map_or_else(
                || callee_of(&parsed.text, call).to_string(),
                |function| dotted_name(parsed, Some(function)),
            );
        let bindings = bindings_at(call, module_bindings, local_bindings);
        let (_, proven, shadowed) = env_state_at(parsed, call, scopes);
        let qualified = if shadowed.contains(callee.split('.').next().unwrap_or("")) {
            None
        } else {
            qualified_callee(&callee, &bindings)
        };
        if is_exempt_forward(&callee, qualified.as_deref(), &shadowed) {
            continue;
        }
        let values = forwarded_arg_values(parsed, call, is_command_runner_callee(&callee));
        if passes_env_value(parsed, &values, &bindings, &proven, &shadowed, has_os) {
            lines.push(line_of(call));
        }
    }
    lines
}

pub fn python_read_lines(parsed: &ParsedFile) -> Vec<usize> {
    if parsed.is_test || is_settings_file(parsed, false) {
        return Vec::new();
    }
    let (module_bindings, local_bindings) = scoped_import_bindings(parsed);
    if defines_settings_class(parsed, &module_bindings) {
        return Vec::new();
    }
    let has_os = any_os_binding(&module_bindings, &local_bindings);
    let scopes = build_python_scopes(parsed, &module_bindings, &local_bindings, has_os);
    let has_env_vars = has_any_env_vars(&scopes);
    if !has_os && !has_env_vars {
        return Vec::new();
    }
    let constants = module_string_constants(parsed);
    let mut lines: HashSet<usize> = forwarded_environ_lines(parsed, &module_bindings, &local_bindings, &scopes, has_os)
        .into_iter()
        .collect();
    for node in parsed.nodes_of(&["call", "subscript", "comparison_operator"]) {
        if is_in_pytest_hook(parsed, node) {
            continue;
        }
        let node_bindings = bindings_at(node, &module_bindings, &local_bindings);
        if let Some(line) = node_read_line(parsed, node, &node_bindings, &constants, &scopes, has_os, has_env_vars) {
            lines.insert(line);
        }
    }
    let mut sorted: Vec<usize> = lines.into_iter().collect();
    sorted.sort_unstable();
    sorted
}
