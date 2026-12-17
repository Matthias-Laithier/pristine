//! SAFE-6 Python injection detection: SQL building, shell execution, eval,
//! and unsafe deserialization.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_calls::{import_bindings, keyword_values, positional_arguments, qualified_callee};
use crate::syntax::python_scopes::{
    defined_function, enclosing_scope, module_root, own_scope_nodes, parameters, returned_values,
};
use crate::syntax::python_strings::{STRING_KINDS, built_string, interpolations};
use crate::syntax::{COMPREHENSION_KINDS, ParsedFile, line_of, named_children};

const EVAL_LENGTH: usize = 4;
const SHELL_FUNCTIONS: &[&str] = &[
    "os.system",
    "os.popen",
    "subprocess.getoutput",
    "subprocess.getstatusoutput",
    "asyncio.create_subprocess_shell",
];
const EVALUATING_BUILTINS: &[&str] = &["eval", "exec"];
const UNSAFE_DESERIALIZERS: &[&str] = &[
    "pickle.load",
    "pickle.loads",
    "yaml.unsafe_load",
    "yaml.unsafe_load_all",
];
const LOADER_DESERIALIZERS: &[&str] = &["yaml.load", "yaml.load_all"];
const UNSAFE_LOADERS: &[&str] = &[
    "Loader",
    "FullLoader",
    "UnsafeLoader",
    "CLoader",
    "CFullLoader",
    "CUnsafeLoader",
];
const EXEC_MODULE_TOKENS: &[(&str, &[&str])] = &[
    ("os", &["system", "popen"]),
    ("subprocess", &["shell", "output"]),
    ("asyncio", &["create_subprocess_shell"]),
    ("pickle", &["load"]),
    ("yaml", &["load"]),
];
const EXEC_FIRST_CHARS: &[u8] = b"osapy";
const SHELL_FIX: &str = "pass an argument list without a shell";
const EVAL_FIX: &str = "parse the value into data, such as with ast.literal_eval or json.loads";
const DESERIALIZER_FIX: &str = "load a data format such as JSON, or yaml.safe_load";

const SQL_FUNCTIONS: &[&str] = &[
    "execute",
    "executemany",
    "executescript",
    "fetch",
    "fetchrow",
    "fetchval",
    "fetch_all",
    "fetch_one",
    "text",
    "raw",
];
const SQL_TEXT_MARKERS: &[&str] = &["execute", "fetch", "text", "raw"];
const SQL_KWARGS: &[&str] = &["sql", "statement", "query"];
const SQL_FIX: &str = "pass values as bound parameters, and map identifiers through a fixed literal mapping";

const ASSIGNMENT_KINDS: &[&str] = &["assignment", "augmented_assignment"];
const MUTATING_METHODS: &[&str] = &["append", "extend", "insert", "add", "update", "setdefault"];
const BUILTIN_CONVERSIONS: &[&str] = &["int", "float", "len", "bool"];
const SQL_ESCAPING_APIS: &[&str] = &[
    "psycopg.sql.Identifier",
    "psycopg.sql.Literal",
    "psycopg2.sql.Identifier",
    "psycopg2.sql.Literal",
    "psycopg2.extensions.quote_ident",
];
const SHELL_ESCAPING_APIS: &[&str] = &["shlex.quote"];
const HTML_ESCAPING_APIS: &[&str] = &["html.escape", "markupsafe.escape", "markupsafe.Markup.escape"];
const PREPARER_METHODS: &[&str] = &["quote", "quote_identifier", "quote_schema"];
const REQUEST_ATTRIBUTES: &[&str] = &["GET", "POST", "META", "FILES", "COOKIES", "REQUEST"];
const LITERAL_KINDS: &[&str] = &["integer", "float", "true", "false", "none"];

static SQL_START: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\A\s*(?:--[^\n]*\n\s*)*(SELECT|INSERT|UPDATE|DELETE|WITH|CREATE|DROP|ALTER)\b")
        .expect("valid sql start regex")
});
static CONSTANT_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^_*[A-Z][A-Z0-9_]*$").expect("valid constant name regex"));

pub struct FlowCache {
    bindings: HashMap<String, String>,
}

impl FlowCache {
    fn new(parsed: &ParsedFile) -> Self {
        Self {
            bindings: import_bindings(parsed),
        }
    }
}

fn store_target(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if ASSIGNMENT_KINDS.contains(&node.kind()) {
        let target = node.child_by_field_name("left")?;
        let holder = if target.kind() == "subscript" {
            target.child_by_field_name("value")
        } else {
            Some(target)
        }?;
        return (holder.kind() == "identifier").then(|| parsed.node_text(holder).to_string());
    }
    if node.kind() != "call" {
        return None;
    }
    let function = node
        .child_by_field_name("function")
        .filter(|fun| fun.kind() == "attribute")?;
    if !MUTATING_METHODS.contains(&parsed.text_of(function.child_by_field_name("attribute")).unwrap_or("")) {
        return None;
    }
    let receiver = function.child_by_field_name("object")?;
    (receiver.kind() == "identifier").then(|| parsed.node_text(receiver).to_string())
}

fn scope_stores<'tree>(parsed: &ParsedFile, scope: Node<'tree>) -> HashMap<String, Vec<Node<'tree>>> {
    let mut stores: HashMap<String, Vec<Node<'tree>>> = HashMap::new();
    for node in own_scope_nodes(scope) {
        if let Some(target) = store_target(parsed, node) {
            stores.entry(target).or_default().push(node);
        }
    }
    stores
}

fn assigned_values<'tree>(
    parsed: &ParsedFile,
    scope: Node<'tree>,
    name: &str,
    before: Node<'tree>,
    _cache: &mut FlowCache,
) -> Vec<Node<'tree>> {
    let stores = scope_stores(parsed, scope);
    let earlier: Vec<Node<'tree>> = stores
        .get(name)
        .map(|nodes| {
            nodes
                .iter()
                .copied()
                .filter(|node| node.end_byte() < before.start_byte())
                .collect()
        })
        .unwrap_or_default();
    let mut stored: Vec<Node<'tree>> = earlier
        .iter()
        .filter(|node| ASSIGNMENT_KINDS.contains(&node.kind()))
        .filter_map(|node| node.child_by_field_name("right"))
        .collect();
    if stored.is_empty() {
        return stored;
    }
    for node in earlier.iter().filter(|node| node.kind() == "call") {
        if let Some(args) = node.child_by_field_name("arguments") {
            stored.extend(named_children(args));
        }
    }
    stored
}

fn is_constant_reference(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    let tail = parts.last().copied().unwrap_or("");
    if !CONSTANT_NAME.is_match(tail) || REQUEST_ATTRIBUTES.contains(&tail) {
        return false;
    }
    parts.len() == 1 || parts[0].chars().next().is_some_and(char::is_uppercase)
}

fn is_identifier_preparer(parsed: &ParsedFile, receiver: Node<'_>, cache: &mut FlowCache) -> bool {
    if receiver.kind() == "attribute" {
        return parsed.text_of(receiver.child_by_field_name("attribute")) == Some("identifier_preparer");
    }
    if receiver.kind() != "identifier" {
        return false;
    }
    let values = assigned_values(
        parsed,
        enclosing_scope(receiver),
        parsed.node_text(receiver),
        receiver,
        cache,
    );
    !values.is_empty()
        && values
            .into_iter()
            .all(|value| is_identifier_preparer(parsed, value, cache))
}

fn escaping_apis(context: &str) -> Vec<&'static str> {
    match context {
        "sql" => SQL_ESCAPING_APIS.to_vec(),
        "shell" => SHELL_ESCAPING_APIS.to_vec(),
        "eval" => Vec::new(),
        _ => [SQL_ESCAPING_APIS, SHELL_ESCAPING_APIS, HTML_ESCAPING_APIS].concat(),
    }
}

fn is_escaping_api(parsed: &ParsedFile, call: Node<'_>, cache: &mut FlowCache, context: &str) -> bool {
    let callee = callee_of(&parsed.text, call);
    let allowed = escaping_apis(context);
    if BUILTIN_CONVERSIONS.contains(&callee.as_ref())
        || qualified_callee(&callee, &cache.bindings).is_some_and(|qualified| allowed.contains(&qualified.as_str()))
    {
        return true;
    }
    if context != "sql" && context != "any" {
        return false;
    }
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    let receiver = function.child_by_field_name("object");
    PREPARER_METHODS.contains(&parsed.text_of(function.child_by_field_name("attribute")).unwrap_or(""))
        && receiver.is_some_and(|receiver| is_identifier_preparer(parsed, receiver, cache))
}

fn local_helper<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> Option<Node<'tree>> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "identifier" {
        return None;
    }
    defined_function(&parsed.text, module_root(call), Some(parsed.node_text(function)))
}

fn enclosing_loops<'tree>(node: Node<'tree>) -> Vec<Node<'tree>> {
    let mut loops = Vec::new();
    let mut parent = node.parent();
    while let Some(ancestor) = parent {
        let clauses = if COMPREHENSION_KINDS.contains(&ancestor.kind()) {
            named_children(ancestor)
        } else {
            vec![ancestor]
        };
        loops.extend(
            clauses
                .into_iter()
                .filter(|clause| matches!(clause.kind(), "for_statement" | "for_in_clause")),
        );
        parent = ancestor.parent();
    }
    loops
}

fn is_constant_name(parsed: &ParsedFile, node: Node<'_>, cache: &mut FlowCache, context: &str) -> bool {
    let name = parsed.node_text(node).to_string();
    let sources: Vec<Node<'_>> = enclosing_loops(node)
        .into_iter()
        .filter(|loop_node| parsed.text_of(loop_node.child_by_field_name("left")) == Some(name.as_str()))
        .filter_map(|loop_node| loop_node.child_by_field_name("right"))
        .filter(|source| !(source.start_byte() <= node.start_byte() && node.end_byte() <= source.end_byte()))
        .collect();
    if sources
        .into_iter()
        .any(|source| is_trusted(parsed, Some(source), cache, context))
    {
        return true;
    }
    let scope = enclosing_scope(node);
    if parameters(&parsed.text, scope).contains_key(&name) {
        return false;
    }
    let values = assigned_values(parsed, scope, &name, node, cache);
    if !values.is_empty() {
        return values
            .into_iter()
            .all(|value| is_trusted(parsed, Some(value), cache, context));
    }
    is_constant_reference(&name)
}

fn is_repeated_literal(parsed: &ParsedFile, node: Node<'_>, cache: &mut FlowCache, context: &str) -> bool {
    if parsed.text_of(node.child_by_field_name("operator")) != Some("*") {
        return false;
    }
    [node.child_by_field_name("left"), node.child_by_field_name("right")]
        .into_iter()
        .flatten()
        .any(|operand| operand.kind() == "list" && is_trusted(parsed, Some(operand), cache, context))
}

fn is_escaping_helper(parsed: &ParsedFile, call: Node<'_>, cache: &mut FlowCache, context: &str) -> bool {
    let Some(helper) = local_helper(parsed, call) else {
        return false;
    };
    if helper.start_byte() <= call.start_byte() && call.start_byte() < helper.end_byte() {
        return false;
    }
    let returned = returned_values(helper);
    if returned.is_empty() {
        return false;
    }
    returned.into_iter().all(|value| {
        let Some(value) = value else {
            return false;
        };
        if subtree_nodes(value)
            .into_iter()
            .any(|child| child.kind() == "call" && local_helper(parsed, child).is_some())
        {
            return false;
        }
        is_trusted(parsed, Some(value), cache, context)
    })
}

fn is_escaping_or_literal_join(parsed: &ParsedFile, node: Node<'_>, cache: &mut FlowCache, context: &str) -> bool {
    let Some(function) = node.child_by_field_name("function") else {
        return false;
    };
    let Some(arguments) = node.child_by_field_name("arguments") else {
        return false;
    };
    let values: Vec<Node<'_>> = if arguments.kind() == "argument_list" {
        named_children(arguments)
    } else {
        vec![arguments]
    };
    let literal_join = function.kind() == "attribute"
        && parsed.text_of(function.child_by_field_name("attribute")) == Some("join")
        && is_trusted(parsed, function.child_by_field_name("object"), cache, context)
        && values
            .iter()
            .all(|value| is_trusted(parsed, Some(*value), cache, context));
    literal_join || is_escaping_api(parsed, node, cache, context) || is_escaping_helper(parsed, node, cache, context)
}

fn is_trusted(parsed: &ParsedFile, node: Option<Node<'_>>, cache: &mut FlowCache, context: &str) -> bool {
    let Some(node) = node else {
        return false;
    };
    if LITERAL_KINDS.contains(&node.kind()) {
        return true;
    }
    match node.kind() {
        "string" | "concatenated_string" => interpolations(node)
            .into_iter()
            .all(|value| is_trusted(parsed, Some(value), cache, context)),
        "list" | "tuple" | "set" | "parenthesized_expression" => named_children(node)
            .into_iter()
            .all(|child| is_trusted(parsed, Some(child), cache, context)),
        kind if COMPREHENSION_KINDS.contains(&kind) => {
            is_trusted(parsed, node.child_by_field_name("body"), cache, context)
        }
        "subscript" => is_trusted(parsed, node.child_by_field_name("value"), cache, context),
        "attribute" => is_constant_reference(parsed.node_text(node)),
        "identifier" => is_constant_name(parsed, node, cache, context),
        "binary_operator" => is_repeated_literal(parsed, node, cache, context),
        "call" => is_escaping_or_literal_join(parsed, node, cache, context),
        _ => false,
    }
}

fn is_built_sql(parsed: &ParsedFile, node: Node<'_>, cache: &mut FlowCache) -> bool {
    let Some(built) = built_string(&parsed.text, node) else {
        return false;
    };
    if !STRING_KINDS.contains(&built.template.kind()) {
        return false;
    }
    let template = built.template;
    let head = if template.kind() == "concatenated_string" && template.named_child_count() > 0 {
        template.named_child(0).unwrap_or(template)
    } else {
        template
    };
    let parts = if head.kind() == "string" {
        named_children(head)
    } else {
        Vec::new()
    };
    let lead = parts
        .get(1)
        .filter(|part| part.kind() == "string_content")
        .and_then(|part| parsed.text_of(Some(*part)))
        .unwrap_or("");
    if !SQL_START.is_match(lead) {
        return false;
    }
    !built
        .values
        .into_iter()
        .all(|value| is_trusted(parsed, Some(value), cache, "sql"))
}

fn sql_target_arg<'tree>(parsed: &ParsedFile, args_node: Option<Node<'tree>>) -> Option<Node<'tree>> {
    let args_node = args_node?;
    let args = named_children(args_node);
    if let Some(first) = positional_arguments(&args).first() {
        return Some(*first);
    }
    let keywords = keyword_values(&parsed.text, &args);
    SQL_KWARGS.iter().find_map(|name| keywords.get(*name).copied())
}

fn is_dynamic_sql_arg(parsed: &ParsedFile, arg: Node<'_>, cache: &mut FlowCache) -> bool {
    if is_built_sql(parsed, arg, cache) {
        return true;
    }
    if arg.kind() != "identifier" {
        return false;
    }
    let name = parsed.node_text(arg);
    if name.is_empty() {
        return false;
    }
    assigned_values(parsed, enclosing_scope(arg), name, arg, cache)
        .into_iter()
        .any(|value| is_built_sql(parsed, value, cache))
}

fn scan_sql(parsed: &ParsedFile, cache: &mut FlowCache, out: &mut Vec<(usize, String)>) {
    let text = &parsed.text;
    if !parsed.has_kind("string") || !SQL_TEXT_MARKERS.iter().any(|marker| text.contains(marker)) {
        return;
    }
    if !parsed.has_kind("interpolation") && !parsed.has_kind("binary_operator") && !text.contains(".format") {
        return;
    }
    let is_ascii = parsed.is_ascii();
    for node in parsed.nodes_of(&["call"]) {
        if node.named_child_count() == 0 {
            continue;
        }
        let function = node.named_child(0).expect("named child");
        if is_ascii {
            let slice = text.get(function.start_byte()..function.end_byte()).unwrap_or("");
            if !SQL_FUNCTIONS.iter().any(|suffix| slice.ends_with(suffix)) {
                continue;
            }
        }
        let tail = if function.kind() == "attribute" {
            function.child_by_field_name("attribute").unwrap_or(function)
        } else {
            function
        };
        if !parsed
            .text_of(Some(tail))
            .is_some_and(|tail| SQL_FUNCTIONS.contains(&tail))
        {
            continue;
        }
        let raw = parsed.text_of(Some(function)).unwrap_or("");
        let callee = raw.split_whitespace().collect::<String>();
        let arg = sql_target_arg(parsed, node.child_by_field_name("arguments"));
        if SQL_FUNCTIONS.contains(&callee.rsplit('.').next().unwrap_or(""))
            && arg.is_some_and(|arg| is_dynamic_sql_arg(parsed, arg, cache))
        {
            out.push((
                line_of(node),
                format!("'{callee}' receives SQL built from non-literal values; {SQL_FIX}"),
            ));
        }
    }
}

fn call_injection(
    parsed: &ParsedFile,
    callee: &str,
    qualified: &str,
    arguments: &[Node<'_>],
    cache: &mut FlowCache,
) -> Option<String> {
    let sub_shell = if qualified.starts_with("subprocess.") {
        keyword_values(&parsed.text, arguments).get("shell").copied()
    } else {
        None
    };
    let shell = SHELL_FUNCTIONS.contains(&qualified)
        || sub_shell.is_some_and(|value| parsed.text_of(Some(value)) == Some("True"));
    let evaluates = EVALUATING_BUILTINS.contains(&callee) && qualified.is_empty();
    let command = if shell || evaluates {
        positional_arguments(arguments).first().copied()
    } else {
        None
    };
    let context = if shell { "shell" } else { "eval" };
    let is_dynamic = command.is_some_and(|command| !is_trusted(parsed, Some(command), cache, context));
    if is_dynamic && shell {
        return Some(format!(
            "'{callee}' runs a shell command built from non-literal values; {SHELL_FIX}"
        ));
    }
    if is_dynamic && evaluates {
        return Some(format!("'{callee}' evaluates a non-literal value as code; {EVAL_FIX}"));
    }
    if UNSAFE_DESERIALIZERS.contains(&qualified) {
        return Some(format!(
            "'{callee}' can construct arbitrary objects from its input; {DESERIALIZER_FIX}"
        ));
    }
    if LOADER_DESERIALIZERS.contains(&qualified) {
        let positional = positional_arguments(arguments);
        let loader = keyword_values(&parsed.text, arguments)
            .get("Loader")
            .copied()
            .or_else(|| positional.get(1).copied());
        if loader.is_none()
            || parsed
                .text_of(loader)
                .unwrap_or("")
                .rsplit('.')
                .next()
                .is_some_and(|tail| UNSAFE_LOADERS.contains(&tail))
        {
            return Some(format!(
                "'{callee}' can construct arbitrary objects from its input; {DESERIALIZER_FIX}"
            ));
        }
    }
    None
}

fn active_exec_modules(parsed: &ParsedFile) -> Vec<String> {
    let text = &parsed.text;
    let is_ascii = parsed.is_ascii();
    let mut targets: Vec<Node<'_>> = Vec::new();
    for statement in parsed.nodes_of(&["import_statement"]) {
        if statement.named_child_count() == 1 {
            if let Some(child) = statement.named_child(0) {
                targets.push(if child.kind() == "aliased_import" {
                    child.child_by_field_name("name").unwrap_or(child)
                } else {
                    child
                });
            }
        } else {
            targets.extend(parsed.child_nodes_by_field(statement, "name"));
        }
    }
    for statement in parsed.nodes_of(&["import_from_statement"]) {
        if let Some(module) = statement.child_by_field_name("module_name") {
            targets.push(module);
        }
    }
    let mut heads: Vec<String> = Vec::new();
    for target in targets {
        if is_ascii && !EXEC_FIRST_CHARS.contains(&text.as_bytes()[target.start_byte()]) {
            continue;
        }
        let head = parsed
            .text_of(Some(target))
            .unwrap_or("")
            .split('.')
            .next()
            .unwrap_or("")
            .to_string();
        if !head.is_empty() && !heads.contains(&head) {
            heads.push(head);
        }
    }
    heads
        .into_iter()
        .filter(|head| {
            EXEC_MODULE_TOKENS
                .iter()
                .any(|(module, tokens)| module == head && tokens.iter().any(|token| text.contains(token)))
        })
        .collect()
}

fn eval_callee(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if node.named_child_count() == 0 {
        return None;
    }
    if parsed.is_ascii() {
        let start = node.start_byte();
        let slice = parsed.text.get(start..start + EVAL_LENGTH).unwrap_or("");
        if !EVALUATING_BUILTINS.contains(&slice) {
            return None;
        }
        let function = node.named_child(0)?;
        let ok = function.kind() == "identifier" && function.end_byte() - function.start_byte() == EVAL_LENGTH;
        return ok.then(|| slice.to_string());
    }
    let function = node.named_child(0)?;
    if function.kind() != "identifier" {
        return None;
    }
    let callee = parsed.node_text(function);
    EVALUATING_BUILTINS.contains(&callee).then(|| callee.to_string())
}

fn scan_eval_only(parsed: &ParsedFile, calls: &[Node<'_>], out: &mut Vec<(usize, String)>) {
    let text = &parsed.text;
    let is_ascii = parsed.is_ascii();
    if !is_ascii && !text.contains("eval") && !text.contains("exec") {
        return;
    }
    let mut cache: Option<FlowCache> = None;
    for &node in calls {
        if is_ascii && text.as_bytes().get(node.start_byte()) != Some(&b'e') {
            continue;
        }
        let Some(callee) = eval_callee(parsed, node) else {
            continue;
        };
        let cache = cache.get_or_insert_with(|| FlowCache::new(parsed));
        if cache.bindings.contains_key(&callee) {
            continue;
        }
        let Some(arguments) = node.child_by_field_name("arguments") else {
            continue;
        };
        if let Some(message) = call_injection(parsed, &callee, "", &named_children(arguments), cache) {
            out.push((line_of(node), message));
        }
    }
}

fn scan_execution(parsed: &ParsedFile, out: &mut Vec<(usize, String)>) {
    let calls = parsed.nodes_of(&["call"]);
    if calls.is_empty() {
        return;
    }
    let active_modules = active_exec_modules(parsed);
    let mut cache = if active_modules.is_empty() {
        None
    } else {
        Some(FlowCache::new(parsed))
    };
    let bindings: HashMap<String, String> = cache
        .as_ref()
        .map(|cache| {
            cache
                .bindings
                .iter()
                .filter(|(_, target)| active_modules.contains(&target.split('.').next().unwrap_or("").to_string()))
                .map(|(name, target)| (name.clone(), target.clone()))
                .collect()
        })
        .unwrap_or_default();
    if bindings.is_empty() {
        scan_eval_only(parsed, &calls, out);
        return;
    }
    let cache = cache.as_mut().expect("cache for active modules");
    let text = &parsed.text;
    let is_ascii = parsed.is_ascii();
    let mut first_chars: Vec<u8> = bindings
        .keys()
        .filter_map(|name| name.as_bytes().first().copied())
        .collect();
    first_chars.push(b'e');
    for node in calls {
        if is_ascii && !first_chars.contains(&text.as_bytes()[node.start_byte()]) {
            continue;
        }
        if node.named_child_count() == 0 {
            continue;
        }
        let function = node.named_child(0).expect("named child");
        let raw = parsed.text_of(Some(function)).unwrap_or("");
        let callee = raw.split_whitespace().collect::<String>();
        let qualified = qualified_callee(&callee, &bindings).unwrap_or_default();
        if qualified.is_empty()
            && (!EVALUATING_BUILTINS.contains(&callee.as_str()) || cache.bindings.contains_key(&callee))
        {
            continue;
        }
        let Some(arguments) = node.child_by_field_name("arguments") else {
            continue;
        };
        if let Some(message) = call_injection(parsed, &callee, &qualified, &named_children(arguments), cache) {
            out.push((line_of(node), message));
        }
    }
}

pub fn scan_python(parsed: &ParsedFile) -> Vec<(usize, String)> {
    if !parsed.has_kind("call") {
        return Vec::new();
    }
    let mut out = Vec::new();
    {
        let mut cache = FlowCache::new(parsed);
        scan_sql(parsed, &mut cache, &mut out);
    }
    scan_execution(parsed, &mut out);
    out
}

pub fn findings(parsed: &ParsedFile) -> Vec<Finding> {
    scan_python(parsed)
        .into_iter()
        .map(|(line, message)| {
            Finding::code(
                parsed.path.clone(),
                line,
                super::CHECK_ID,
                crate::reports::findings::Severity::Error,
                message,
            )
        })
        .collect()
}
