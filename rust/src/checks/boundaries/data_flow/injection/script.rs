//! SAFE-6 JS/TS injection detection: markup, shell executors, Prisma raw
//! queries, eval, and interpolated SQL templates.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::checks::boundaries::data_flow::injection::CHECK_ID;
use crate::clients::literals::string_content;
use crate::clients::script_calls::bound_names;
use crate::clients::script_imports::{binding_targets, import_bindings, is_type_only_import};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::module_statements;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of, named_children, node_text};

const DEFAULT: &str = "default";
const NAMESPACE: &str = "*";
const EVAL_LENGTH: usize = 4;
const MARKUP_PROPERTIES: &[&str] = &["innerHTML", "outerHTML"];
const ASSIGNMENT_KINDS: &[&str] = &["assignment_expression", "augmented_assignment_expression"];
const DANGEROUS_ATTRIBUTE: &str = "dangerouslySetInnerHTML";
const RAW_UNSAFE_METHODS: &[&str] = &["$queryRawUnsafe", "$executeRawUnsafe"];
const SQL_QUERY_METHODS: &[&str] = &["query", "execute", "raw"];
const CHILD_PROCESS_MODULES: &[&str] = &["child_process", "node:child_process"];
const SHELL_EXECUTORS: &[&str] = &["exec", "execSync"];
const PROMISIFIERS: &[&str] = &["promisify", "util.promisify"];
const MARKUP_FIX: &str =
    "render text through the framework or textContent, or sanitize the markup at one owning boundary";
const RAW_FIX: &str = "use the tagged $queryRaw or $executeRaw template, which binds every value";
const EVAL_FIX: &str = "parse the value into data, such as with JSON.parse";
const SHELL_FIX: &str = "pass an argument list to execFile or spawn without a shell";
const SQL_FIX: &str =
    "use parameterized placeholders ($1 / ?) instead of interpolating values into a SQL template literal";

const NUMBER_CONVERSIONS: &[&str] = &["Number", "parseInt", "parseFloat"];
const ESCAPING_EXPORTS: &[(&str, &str)] = &[
    ("dompurify", "sanitize"),
    ("isomorphic-dompurify", "sanitize"),
    ("sanitize-html", DEFAULT),
    ("escape-html", DEFAULT),
    ("lodash", "escape"),
    ("lodash-es", "escape"),
    ("lodash/escape", DEFAULT),
    ("he", "escape"),
    ("he", "encode"),
];
const DEFAULT_OBJECT_PACKAGES: &[&str] = &["dompurify", "isomorphic-dompurify", "lodash", "he"];
const REQUEST_ATTRIBUTES: &[&str] = &["GET", "POST", "META", "FILES", "COOKIES", "REQUEST"];
const LITERAL_KINDS: &[&str] = &["string", "number", "true", "false", "null", "undefined"];
const BUILT_KINDS: &[&str] = &["template_string", "binary_expression"];
const TEXT_KINDS: &[&str] = &["string_fragment", "escape_sequence"];

static SQL_TEMPLATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:SELECT|INSERT\s+INTO|UPDATE\s+\w+\s+SET|DELETE\s+FROM|DROP\s+TABLE|ALTER\s+TABLE)\b")
        .expect("valid sql template regex")
});
static CONSTANT_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^_*[A-Z][A-Z0-9_]*$").expect("valid constant name regex"));

fn script_import_map(parsed: &ParsedFile) -> HashMap<String, (String, String)> {
    let mut imports: HashMap<String, (String, String)> = HashMap::new();
    for node in parsed.nodes_of(&["import_statement"]) {
        let Some(source) = string_content(parsed, node.child_by_field_name("source")) else {
            continue;
        };
        if is_type_only_import(node) {
            continue;
        }
        for binding in import_bindings(node) {
            let namespace = binding.kind() == "namespace_import";
            for (local, target) in binding_targets(parsed, binding, &source, true) {
                let member = if namespace {
                    NAMESPACE.to_string()
                } else {
                    target.get(source.len() + 1..).unwrap_or("").to_string()
                };
                imports.insert(local, (source.clone(), member));
            }
        }
    }
    if parsed.text.contains("require") {
        for declarator in parsed.nodes_of(&["variable_declarator"]) {
            let Some(value) = declarator.child_by_field_name("value") else {
                continue;
            };
            if value.kind() != "call_expression"
                || node_text(&parsed.text, value.child_by_field_name("function").unwrap_or(value)) != "require"
            {
                continue;
            }
            let Some(arguments) = value.child_by_field_name("arguments") else {
                continue;
            };
            let Some(first) = named_children(arguments).into_iter().next() else {
                continue;
            };
            let Some(source) = string_content(parsed, Some(first)) else {
                continue;
            };
            let Some(pattern) = declarator.child_by_field_name("name") else {
                continue;
            };
            if pattern.kind() == "identifier" {
                imports.insert(
                    parsed.node_text(pattern).to_string(),
                    (source.clone(), DEFAULT.to_string()),
                );
            }
            if pattern.kind() == "object_pattern" {
                for child in named_children(pattern) {
                    let local = child.child_by_field_name("value").unwrap_or(child);
                    let key = child.child_by_field_name("key").unwrap_or(child);
                    imports.insert(
                        parsed.node_text(local).to_string(),
                        (source.clone(), parsed.node_text(key).to_string()),
                    );
                }
            }
        }
    }
    imports
}

fn child_process_bindings(parsed: &ParsedFile) -> HashMap<String, String> {
    let imports = script_import_map(parsed);
    let mut bindings: HashMap<String, String> = imports
        .into_iter()
        .filter(|(_, (source, _))| CHILD_PROCESS_MODULES.contains(&source.as_str()))
        .map(|(local, (_, member))| {
            let target = if member == DEFAULT || member == NAMESPACE {
                NAMESPACE.to_string()
            } else {
                member
            };
            (local, target)
        })
        .collect();
    if bindings.is_empty() || !parsed.text.contains("promisify") {
        return bindings;
    }
    for node in parsed.nodes_of(&["variable_declarator"]) {
        let Some(value) = node.child_by_field_name("value") else {
            continue;
        };
        if value.kind() != "call_expression"
            || !PROMISIFIERS.contains(&parsed.text_of(value.child_by_field_name("function")).unwrap_or(""))
        {
            continue;
        }
        let Some(args) = value.child_by_field_name("arguments") else {
            continue;
        };
        let Some(first) = named_children(args).into_iter().next() else {
            continue;
        };
        if let Some(target) = bindings.get(parsed.node_text(first)).cloned() {
            if let Some(name) = node.child_by_field_name("name") {
                bindings.insert(parsed.node_text(name).to_string(), target);
            }
        }
    }
    bindings
}

fn first_arg(node: Node<'_>) -> Option<Node<'_>> {
    node.child_by_field_name("arguments")
        .filter(|args| args.named_child_count() > 0)
        .and_then(|args| args.named_child(0))
}

fn scan_processes(parsed: &ParsedFile, out: &mut Vec<(usize, String)>) {
    let text = &parsed.text;
    if !text.contains("child_process") || !text.contains("exec") {
        return;
    }
    let bindings = child_process_bindings(parsed);
    if bindings.is_empty() {
        return;
    }
    let is_ascii = parsed.is_ascii();
    let mut first_chars: Vec<u8> = bindings
        .keys()
        .filter_map(|name| name.as_bytes().first().copied())
        .collect();
    first_chars.sort_unstable();
    for node in parsed.nodes_of(&["call_expression"]) {
        if is_ascii && !first_chars.contains(&text.as_bytes()[node.start_byte()]) {
            continue;
        }
        if node.named_child_count() == 0 {
            continue;
        }
        let function = node.named_child(0).expect("named child");
        let raw = parsed.text_of(Some(function)).unwrap_or("");
        let callee = raw.split_whitespace().collect::<String>();
        let (receiver, member) = callee.rsplit_once('.').unwrap_or(("", callee.as_str()));
        let is_shell = if !receiver.is_empty() {
            bindings.get(receiver).map(String::as_str) == Some(NAMESPACE) && SHELL_EXECUTORS.contains(&member)
        } else {
            bindings
                .get(&callee)
                .is_some_and(|target| SHELL_EXECUTORS.contains(&target.as_str()))
        };
        if is_shell && first_arg(node).is_some_and(|first| is_built(parsed, first)) {
            out.push((
                line_of(node),
                format!("'{callee}' runs a shell command built from non-literal values; {SHELL_FIX}"),
            ));
        }
    }
}

fn html_values<'tree>(parsed: &ParsedFile, attribute: Node<'tree>) -> Vec<Node<'tree>> {
    let mut values = Vec::new();
    for expression in named_children(attribute) {
        if expression.kind() != "jsx_expression" {
            continue;
        }
        for object in named_children(expression) {
            if object.kind() != "object" {
                continue;
            }
            for pair in named_children(object) {
                if pair.kind() == "pair" && parsed.text_of(pair.child_by_field_name("key")) == Some("__html") {
                    values.push(pair.child_by_field_name("value").unwrap_or(pair));
                }
            }
        }
    }
    values
}

fn all_trusted(parsed: &ParsedFile, nodes: &[Node<'_>]) -> bool {
    nodes.iter().all(|value| is_trusted(parsed, *value))
}

fn scan_jsx_markup(parsed: &ParsedFile, out: &mut Vec<(usize, String)>) {
    for node in parsed.nodes_of(&["jsx_attribute"]) {
        if node.named_child_count() == 0 || parsed.text_of(node.named_child(0)) != Some(DANGEROUS_ATTRIBUTE) {
            continue;
        }
        let values = html_values(parsed, node);
        if !all_trusted(parsed, &values) {
            out.push((
                line_of(node),
                format!("'{DANGEROUS_ATTRIBUTE}' renders non-literal markup; {MARKUP_FIX}"),
            ));
        }
    }
}

fn scan_assignment_markup(parsed: &ParsedFile, out: &mut Vec<(usize, String)>) {
    let mut nodes: Vec<Node<'_>> = Vec::new();
    for kind in ASSIGNMENT_KINDS {
        nodes.extend(parsed.nodes_of(&[kind]));
    }
    for node in nodes {
        let Some(left) = node
            .child_by_field_name("left")
            .filter(|left| left.kind() == "member_expression")
        else {
            continue;
        };
        let property = parsed.text_of(left.child_by_field_name("property")).unwrap_or("");
        if MARKUP_PROPERTIES.contains(&property) {
            if let Some(right) = node
                .child_by_field_name("right")
                .filter(|right| !is_trusted(parsed, *right))
            {
                let _ = right;
                out.push((
                    line_of(node),
                    format!("'{property}' receives non-literal markup; {MARKUP_FIX}"),
                ));
            }
        }
    }
}

fn eval_or_raw_message(parsed: &ParsedFile, node: Node<'_>, has_raw: bool, has_eval: bool) -> Option<String> {
    if node.named_child_count() == 0 {
        return None;
    }
    let function = node.named_child(0).expect("named child");
    if has_eval
        && function.kind() == "identifier"
        && (!parsed.is_ascii() || function.end_byte() - function.start_byte() == EVAL_LENGTH)
    {
        let args_node = if parsed.text_of(Some(function)) == Some("eval") {
            node.child_by_field_name("arguments")
        } else {
            None
        };
        let ok = args_node.is_none_or(|args| all_trusted(parsed, &named_children(args)));
        return (!ok).then(|| format!("'eval' evaluates a non-literal value as code; {EVAL_FIX}"));
    }
    if !has_raw || function.kind() != "member_expression" {
        return None;
    }
    if parsed.is_ascii() {
        let slice = parsed
            .text
            .get(function.start_byte()..function.end_byte())
            .unwrap_or("");
        if !slice.ends_with("RawUnsafe") {
            return None;
        }
    }
    let method = parsed.text_of(function.child_by_field_name("property")).unwrap_or("");
    if RAW_UNSAFE_METHODS.contains(&method) && first_arg(node).is_some_and(|first| !is_trusted(parsed, first)) {
        return Some(format!("'{method}' runs SQL built from non-literal values; {RAW_FIX}"));
    }
    None
}

fn scan_call_evals(parsed: &ParsedFile, has_raw: bool, has_eval: bool, out: &mut Vec<(usize, String)>) {
    for node in parsed.nodes_of(&["call_expression"]) {
        if let Some(message) = eval_or_raw_message(parsed, node, has_raw, has_eval) {
            out.push((line_of(node), message));
        }
    }
}

fn has_template_substitution(node: Node<'_>) -> bool {
    named_children(node)
        .iter()
        .any(|child| child.kind() == "template_substitution")
}

fn scan_sql_templates(parsed: &ParsedFile, out: &mut Vec<(usize, String)>) {
    for node in parsed.nodes_of(&["call_expression"]) {
        if node.named_child_count() == 0 {
            continue;
        }
        let function = node.named_child(0).expect("named child");
        if function.kind() != "member_expression" {
            continue;
        }
        let method = parsed.text_of(function.child_by_field_name("property")).unwrap_or("");
        if !SQL_QUERY_METHODS.contains(&method) {
            continue;
        }
        let Some(first) = first_arg(node).filter(|first| first.kind() == "template_string") else {
            continue;
        };
        if !has_template_substitution(first) {
            continue;
        }
        if SQL_TEMPLATE_RE.is_match(parsed.text_of(Some(first)).unwrap_or("")) {
            out.push((
                line_of(node),
                format!("'{method}()' runs SQL built with template literal interpolation; {SQL_FIX}"),
            ));
        }
    }
}

fn scan_new_function(parsed: &ParsedFile, out: &mut Vec<(usize, String)>) {
    for node in parsed.nodes_of(&["new_expression"]) {
        let Some(constructor) = node.child_by_field_name("constructor") else {
            continue;
        };
        if parsed.text_of(Some(constructor)) != Some("Function") {
            continue;
        }
        if let Some(args) = node.child_by_field_name("arguments") {
            if !all_trusted(parsed, &named_children(args)) {
                out.push((
                    line_of(node),
                    format!("'Function' evaluates a non-literal value as code; {EVAL_FIX}"),
                ));
            }
        }
    }
}

fn is_escaping_api(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    if NUMBER_CONVERSIONS.contains(&parsed.text_of(Some(function)).unwrap_or("")) {
        return true;
    }
    let imports = script_import_map(parsed);
    if function.kind() == "identifier" {
        return imports
            .get(parsed.text_of(Some(function)).unwrap_or(""))
            .is_some_and(|(source, member)| ESCAPING_EXPORTS.contains(&(source.as_str(), member.as_str())));
    }
    let (source, imported) = imports
        .get(parsed.text_of(function.child_by_field_name("object")).unwrap_or(""))
        .cloned()
        .unwrap_or_default();
    let is_object =
        imported == NAMESPACE || (imported == DEFAULT && DEFAULT_OBJECT_PACKAGES.contains(&source.as_str()));
    is_object
        && ESCAPING_EXPORTS.contains(&(
            source.as_str(),
            parsed.text_of(function.child_by_field_name("property")).unwrap_or(""),
        ))
}

fn is_trusted(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if LITERAL_KINDS.contains(&node.kind()) {
        return true;
    }
    match node.kind() {
        "identifier" | "member_expression" => is_constant_name(parsed, node),
        "call_expression" => is_escaping_call(parsed, node),
        "array" | "parenthesized_expression" | "binary_expression" | "template_substitution" | "template_string" => {
            is_literal_composite(parsed, node)
        }
        _ => false,
    }
}

fn declared_values<'a>(parsed: &ParsedFile, scope: Node<'a>, use_node: Node<'a>) -> Vec<Node<'a>> {
    let use_name = parsed.node_text(use_node);
    let mut values = Vec::new();
    for statement in named_children(scope) {
        if statement.kind() != "lexical_declaration"
            || statement.child(0).map(|child| child.kind()) != Some("const")
            || statement.end_byte() >= use_node.start_byte()
        {
            continue;
        }
        for declaration in named_children(statement) {
            if parsed.text_of(declaration.child_by_field_name("name")) == Some(use_name) {
                if let Some(value) = declaration.child_by_field_name("value") {
                    values.push(value);
                }
            }
        }
    }
    values
}

fn is_pure_literal(_parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(node) = node else {
        return false;
    };
    if node.kind() != "template_string" {
        return LITERAL_KINDS.contains(&node.kind());
    }
    named_children(node)
        .iter()
        .all(|child| TEXT_KINDS.contains(&child.kind()))
}

fn module_literal_names(parsed: &ParsedFile) -> Vec<String> {
    let mut names = Vec::new();
    for statement in module_statements(parsed.root()) {
        if statement.child(0).map(|child| child.kind()) != Some("const") {
            continue;
        }
        for declaration in named_children(statement) {
            if is_pure_literal(parsed, declaration.child_by_field_name("value")) {
                if let Some(name) = parsed.text_of(declaration.child_by_field_name("name")) {
                    names.push(name.to_string());
                }
            }
        }
    }
    names
}

fn is_script_constant_ref(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    let tail = parts.last().copied().unwrap_or("");
    if !CONSTANT_NAME.is_match(tail) || REQUEST_ATTRIBUTES.contains(&tail) {
        return false;
    }
    parts.len() == 1 || parts[0].chars().next().is_some_and(char::is_uppercase)
}

fn is_script_param(parsed: &ParsedFile, node: Node<'_>, name: &str) -> bool {
    for scope in ancestors(node) {
        if !FUNCTION_KINDS.contains(&scope.kind()) {
            continue;
        }
        let params = scope
            .child_by_field_name("parameters")
            .or_else(|| scope.child_by_field_name("parameter"));
        if bound_names(parsed, params).contains(name) {
            return true;
        }
    }
    false
}

fn is_constant_name(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let text = parsed.node_text(node);
    if module_literal_names(parsed).iter().any(|name| name == text) {
        return true;
    }
    if node.kind() != "identifier" {
        return is_script_constant_ref(text);
    }
    if is_script_param(parsed, node, text) {
        return false;
    }
    let values = ancestors(node)
        .into_iter()
        .find_map(|scope| {
            let values = declared_values(parsed, scope, node);
            (!values.is_empty()).then_some(values)
        })
        .unwrap_or_default();
    if !values.is_empty() {
        return values.into_iter().all(|value| is_trusted(parsed, value));
    }
    is_script_constant_ref(text)
}

fn call_parts<'a>(parsed: &ParsedFile, node: Node<'a>) -> (Option<Node<'a>>, Option<String>, Vec<Node<'a>>) {
    let function = node.child_by_field_name("function");
    let args = node.child_by_field_name("arguments");
    let listed = args.map(named_children).unwrap_or_default();
    let Some(function) = function else {
        return (None, None, listed);
    };
    if function.kind() != "member_expression" {
        return (None, None, listed);
    }
    (
        function.child_by_field_name("object"),
        parsed
            .text_of(function.child_by_field_name("property"))
            .map(str::to_string),
        listed,
    )
}

fn is_literal_sequence(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if node.kind() == "array" {
        return is_trusted(parsed, node);
    }
    let (_, method, args) = if node.kind() == "call_expression" {
        call_parts(parsed, node)
    } else {
        (None, None, Vec::new())
    };
    if method.as_deref() == Some("fill") {
        return args.into_iter().all(|arg| is_trusted(parsed, arg));
    }
    let bodies: Vec<Node<'_>> = args
        .into_iter()
        .filter(|arg| arg.kind() == "arrow_function")
        .filter_map(|arg| arg.child_by_field_name("body"))
        .collect();
    method.as_deref() == Some("map") && bodies.len() == 1 && is_trusted(parsed, bodies[0])
}

fn is_escaping_call(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if is_escaping_api(parsed, node) {
        return true;
    }
    let (receiver, method, args) = call_parts(parsed, node);
    method.as_deref() == Some("join")
        && receiver.is_some_and(|receiver| is_literal_sequence(parsed, receiver))
        && args.into_iter().all(|arg| is_trusted(parsed, arg))
}

fn is_literal_composite(parsed: &ParsedFile, node: Node<'_>) -> bool {
    named_children(node)
        .into_iter()
        .filter(|child| !TEXT_KINDS.contains(&child.kind()))
        .all(|child| is_trusted(parsed, child))
}

fn is_built(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if BUILT_KINDS.contains(&node.kind()) {
        return !is_trusted(parsed, node);
    }
    if node.kind() == "identifier" {
        let values = ancestors(node)
            .into_iter()
            .find_map(|scope| {
                let values = declared_values(parsed, scope, node);
                (!values.is_empty()).then_some(values)
            })
            .unwrap_or_default();
        return values
            .into_iter()
            .any(|value| BUILT_KINDS.contains(&value.kind()) && !is_trusted(parsed, value));
    }
    false
}

pub fn scan_script(parsed: &ParsedFile) -> Vec<Finding> {
    let text = &parsed.text;
    let mut processes: Vec<(usize, String)> = Vec::new();
    let has_calls = parsed.has_kind("call_expression");
    if has_calls {
        scan_processes(parsed, &mut processes);
    }
    let mut found: Vec<(usize, usize, String)> = Vec::new();
    if parsed.has_kind("jsx_attribute") && text.contains("InnerHTML") {
        let mut jsx = Vec::new();
        scan_jsx_markup(parsed, &mut jsx);
        found.extend(jsx.into_iter().map(|(line, message)| (line, 0, message)));
    }
    let has_assign = parsed.has_kind("assignment_expression") || parsed.has_kind("augmented_assignment_expression");
    if has_assign && (text.contains("innerHTML") || text.contains("outerHTML")) {
        let mut markup = Vec::new();
        scan_assignment_markup(parsed, &mut markup);
        found.extend(markup.into_iter().map(|(line, message)| (line, 0, message)));
    }
    let has_raw = text.contains("RawUnsafe");
    if has_calls && (has_raw || text.contains("eval")) {
        let mut evals = Vec::new();
        scan_call_evals(parsed, has_raw, text.contains("eval"), &mut evals);
        found.extend(evals.into_iter().map(|(line, message)| (line, 0, message)));
    }
    if has_calls
        && text.contains("${")
        && (text.contains(".query(") || text.contains(".execute(") || text.contains(".raw("))
    {
        let mut templates = Vec::new();
        scan_sql_templates(parsed, &mut templates);
        found.extend(templates.into_iter().map(|(line, message)| (line, 0, message)));
    }
    if parsed.has_kind("new_expression") && text.contains("Function") {
        let mut functions = Vec::new();
        scan_new_function(parsed, &mut functions);
        found.extend(functions.into_iter().map(|(line, message)| (line, 0, message)));
    }
    let mut ordered: Vec<(usize, String)> = found.into_iter().map(|(line, _, message)| (line, message)).collect();
    if ordered.len() > 1 {
        ordered.sort_by_key(|(line, _)| *line);
    }
    processes
        .into_iter()
        .chain(ordered)
        .map(|(line, message)| Finding::code(parsed.path.clone(), line, CHECK_ID, Severity::Error, message))
        .collect()
}
