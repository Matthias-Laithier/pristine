//! SAFE-13: literal model identifiers and sampling settings at call sites.

pub mod bindings;

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::checks::core::values::support::last_named_child;
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::clients::libraries::PYTHON_MODEL_CLIENTS;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::{subtree_nodes, top_level_statements};
use crate::syntax::python_calls::qualified_callee;
use crate::syntax::python_strings::is_constant_string;
use crate::syntax::{Language, ParsedFile, line_of, node_text};

use self::bindings::{
    has_python_model_family, is_script_model, is_script_tuned, literal_value, model_bindings, model_client,
    script_options,
};

pub const CHECK_ID: &str = "SAFE-13";
pub const MODEL_KEYWORD: &str = "model";
pub const PYTHON_SAMPLING: &[(&str, f64)] = &[("temperature", 0.0), ("top_p", 1.0)];
pub const SCRIPT_SAMPLING: &[(&str, f64)] = &[("temperature", 0.0), ("top_p", 1.0), ("topP", 1.0)];
pub const PYTHON_SETTING_KEYS: &[&str] = &["model", "temperature", "top_p"];
pub const SCRIPT_SETTING_KEYS: &[&str] = &["model", "temperature", "top_p", "topP"];
pub const NUMBER_KINDS: &[&str] = &["integer", "float"];
pub const TYPE_NAME_KINDS: &[&str] = &["identifier", "attribute", "string_content"];
pub const TYPED_PARAMETER_KINDS: &[&str] = &["typed_parameter", "typed_default_parameter"];
pub const BOUND_SOURCE_KINDS: &[&str] = &["typed_parameter", "typed_default_parameter", "assignment", "as_pattern"];
pub const FIX: &str =
    "read it from a typed configuration field, so a model switch reaches every caller and evals judge it";
pub const SUMMARY: &str = "Python and JS/TS calls passing a literal model identifier or a literal temperature or top_p/topP, directly or through a same-module literal constant. Any literal model counts on a call to a model SDK client (openai, anthropic, mistralai, google.generativeai, cohere) resolved through imports, assignments, annotations, and with-statements; elsewhere, a literal naming a known model family or a vendor-prefixed model marks the call. Temperature 0, top_p 1, tests, and shebang scripts are exempt.";

static DECIMAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?\z").expect("valid decimal regex"));
static IDENTIFIER_TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[\w.:@/-]+\z").expect("valid identifier token regex"));
static VENDOR_PREFIXED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[\w.-]+/[\w.:@-]+\z").expect("valid vendor-prefixed regex"));

fn is_python_model(parsed: &ParsedFile, node: Node<'_>, is_client: bool) -> bool {
    let text = parsed.node_text(node).trim_matches(|ch| ch == '\'' || ch == '"');
    if !is_constant_string(node) || !IDENTIFIER_TOKEN.is_match(text) {
        return false;
    }
    is_client || has_python_model_family(text) || VENDOR_PREFIXED.is_match(text)
}

fn is_python_tuned(parsed: &ParsedFile, node: Node<'_>, neutral: f64) -> bool {
    let op = if node.kind() == "unary_operator" {
        last_named_child(node).unwrap_or(node)
    } else {
        node
    };
    if !NUMBER_KINDS.contains(&op.kind()) {
        return false;
    }
    let text = parsed.node_text(op).replace('_', "");
    if !DECIMAL.is_match(&text) {
        return true;
    }
    text.parse::<f64>() != Ok(neutral)
}

fn resolved<'a>(parsed: &ParsedFile, value: Node<'a>, literals: &FxHashMap<&str, Node<'a>>) -> Node<'a> {
    if value.kind() != "identifier" {
        return value;
    }
    literals.get(parsed.node_text(value)).copied().unwrap_or(value)
}

fn is_model_sdk(name: &str, bindings: &HashMap<String, String>) -> bool {
    let Some(qualified) = qualified_callee(name, bindings) else {
        return false;
    };
    PYTHON_MODEL_CLIENTS
        .iter()
        .any(|client| qualified == *client || qualified.strip_prefix(client).is_some_and(|rest| rest.starts_with('.')))
}

fn bound_sources(node: Node<'_>) -> Vec<(Option<Node<'_>>, Option<Node<'_>>)> {
    match node.kind() {
        "assignment" => {
            let left = node.child_by_field_name("left");
            vec![
                (left, node.child_by_field_name("right")),
                (left, node.child_by_field_name("type")),
            ]
        }
        "typed_parameter" | "typed_default_parameter" => vec![(
            node.child_by_field_name("name").or_else(|| node.named_child(0)),
            node.child_by_field_name("type"),
        )],
        "as_pattern" => vec![(node.child_by_field_name("alias"), node.named_child(0))],
        _ => Vec::new(),
    }
}

fn python_clients(parsed: &ParsedFile, bindings: &HashMap<String, String>) -> FxHashSet<String> {
    let mut clients = FxHashSet::default();
    for node in parsed.nodes_of(BOUND_SOURCE_KINDS) {
        for (target, source) in bound_sources(node) {
            let (Some(target), Some(source)) = (target, source) else {
                continue;
            };
            let matched = if source.kind() == "call" {
                is_model_sdk(callee_of(&parsed.text, source).as_ref(), bindings)
            } else if source.kind() == "type" {
                subtree_nodes(source)
                    .into_iter()
                    .filter(|node| TYPE_NAME_KINDS.contains(&node.kind()))
                    .any(|node| is_model_sdk(parsed.node_text(node), bindings))
            } else {
                false
            };
            if matched {
                clients.insert(parsed.node_text(target).to_string());
            }
        }
    }
    clients
}

fn is_client_call(callee: &str, bindings: &HashMap<String, String>, clients: &FxHashSet<String>) -> bool {
    if is_model_sdk(callee, bindings) {
        return true;
    }
    let mut prefix = String::new();
    for (index, part) in callee.split('.').enumerate() {
        if index > 0 {
            if clients.contains(&prefix) {
                return true;
            }
            prefix.push('.');
        }
        prefix.push_str(part);
    }
    false
}

fn hardcoded<'a>(
    values: &FxHashMap<&str, Node<'a>>,
    sampling: &[(&'static str, f64)],
    is_client: bool,
    resolve: impl Fn(Node<'a>) -> Node<'a>,
    is_model: impl Fn(Node<'a>, bool) -> bool,
    is_tuned: impl Fn(Node<'a>, f64) -> bool,
) -> Vec<(&'static str, Node<'a>)> {
    let mut found = Vec::new();
    let mut names_model = false;
    if let Some(&model) = values.get(MODEL_KEYWORD)
        && is_model(resolve(model), is_client)
    {
        names_model = true;
        found.push((MODEL_KEYWORD, model));
    }
    if !(is_client || names_model) {
        return found;
    }
    for (name, neutral) in sampling {
        if let Some(&value) = values.get(name)
            && is_tuned(resolve(value), *neutral)
        {
            found.push((*name, value));
        }
    }
    found
}

fn setting_finding<'a>(
    parsed: &ParsedFile,
    name: &str,
    value: Node<'a>,
    literals: &FxHashMap<&str, Node<'a>>,
) -> Finding {
    let literal = resolved(parsed, value, literals);
    let origin = if literal.id() == value.id() {
        String::new()
    } else {
        format!(", a module constant holding {},", parsed.node_text(literal))
    };
    Finding::code(
        parsed.path.clone(),
        line_of(value),
        CHECK_ID,
        Severity::Warning,
        format!(
            "'{name}={}'{origin} hardcodes a model setting at a call site; {FIX}",
            parsed.node_text(value)
        ),
    )
}

fn python_candidates<'a>(parsed: &'a ParsedFile) -> Vec<(Node<'a>, FxHashMap<&'a str, Node<'a>>)> {
    let text = parsed.text.as_str();
    let mut calls: Vec<Node<'a>> = Vec::new();
    let mut slots: FxHashMap<usize, usize> = FxHashMap::default();
    let mut values: Vec<FxHashMap<&'a str, Node<'a>>> = Vec::new();
    for argument in parsed.nodes_of(&["keyword_argument"]) {
        let name = argument
            .child_by_field_name("name")
            .map(|name| node_text(text, name))
            .unwrap_or("");
        if !PYTHON_SETTING_KEYS.contains(&name) {
            continue;
        }
        let Some(arguments) = argument.parent() else {
            continue;
        };
        if arguments.kind() != "argument_list" {
            continue;
        }
        let Some(call) = arguments.parent() else {
            continue;
        };
        if call.kind() != "call" {
            continue;
        }
        let slot = *slots.entry(call.id()).or_insert_with(|| {
            calls.push(call);
            values.push(FxHashMap::default());
            calls.len() - 1
        });
        values[slot].insert(name, argument.child_by_field_name("value").unwrap_or(argument));
    }
    calls.into_iter().zip(values).collect()
}

fn python_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let candidates = python_candidates(parsed);
    if candidates.is_empty() {
        return Vec::new();
    }
    let text = parsed.text.as_str();
    let literals: FxHashMap<&str, Node<'_>> = top_level_statements(parsed)
        .into_iter()
        .filter(|statement| statement.kind() == "assignment")
        .filter_map(|statement| {
            let name = statement.child_by_field_name("left")?;
            let value = statement.child_by_field_name("right")?;
            Some((node_text(text, name), value))
        })
        .collect();
    let bindings = parsed.import_bindings();
    let clients = python_clients(parsed, &bindings);
    let mut findings = Vec::new();
    for (call, values) in candidates {
        let is_client = is_client_call(callee_of(text, call).as_ref(), &bindings, &clients);
        for (name, value) in hardcoded(
            &values,
            PYTHON_SAMPLING,
            is_client,
            |node| resolved(parsed, node, &literals),
            |node, is_client| is_python_model(parsed, node, is_client),
            |node, neutral| is_python_tuned(parsed, node, neutral),
        ) {
            findings.push(setting_finding(parsed, name, value, &literals));
        }
    }
    findings.sort_by_key(|finding| finding.line);
    findings
}

fn script_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let candidates: Vec<(Node<'_>, FxHashMap<&str, Node<'_>>)> = parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter_map(|call| {
            let values = script_options(parsed, call);
            (!values.is_empty() && values.keys().any(|key| SCRIPT_SETTING_KEYS.contains(key))).then_some((call, values))
        })
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    let bound = model_bindings(parsed);
    let mut findings = Vec::new();
    for (call, values) in candidates {
        let is_client = model_client(parsed, call, &bound);
        for (name, value) in hardcoded(
            &values,
            SCRIPT_SAMPLING,
            is_client,
            |node| literal_value(parsed, node, &bound),
            |node, is_client| is_script_model(parsed, node, is_client),
            |node, neutral| is_script_tuned(parsed, node, neutral),
        ) {
            findings.push(setting_finding(parsed, name, value, &FxHashMap::default()));
        }
    }
    findings
}

pub fn check_model_settings_literals(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test || parsed.text.starts_with("#!") {
        return Vec::new();
    }
    match parsed.language {
        Language::Python => python_findings(parsed),
        _ => script_findings(parsed),
    }
}

fn mentions_setting(parsed: &ParsedFile) -> bool {
    let tokens: &[&str] = if parsed.language == Language::Python {
        PYTHON_SETTING_KEYS
    } else {
        SCRIPT_SETTING_KEYS
    };
    tokens.iter().any(|token| parsed.text.contains(token))
}

pub fn run(parsed: &ParsedFile) -> Vec<Finding> {
    let marker = if parsed.language == Language::Python {
        "keyword_argument"
    } else {
        "object"
    };
    if parsed.is_test || parsed.text.starts_with("#!") || !parsed.has_kind(marker) || !mentions_setting(parsed) {
        return Vec::new();
    }
    check_model_settings_literals(parsed)
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Hardcoded Model Settings",
    summary: SUMMARY,
    languages: CheckLanguages::All,
    run,
};
