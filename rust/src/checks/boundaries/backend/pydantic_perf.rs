use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_scopes::parameters;
use crate::syntax::{Language, ParsedFile, line_of};

use super::common::{
    Bindings, CALL, call_arg_or_kw, callee, children, field_children, finding, head, keyword_values,
    positional_arguments, qualified_callee, sorted, tail, text,
};
use super::settings_providers::has_cache_decorator;

pub const CHECK_ID: &str = "SAFE-33";
const TYPE_ADAPTER: &str = "pydantic.TypeAdapter";
const ADAPTER_BINDINGS: &[&str] = &["pydantic", TYPE_ADAPTER];
const DUMP_BINDINGS: &[&str] = &["json", "json.dumps"];
const JSON_LOADS: &[&str] = &["json.loads", "orjson.loads"];
const TYPE_ADAPTER_MSG: &str =
    "constructing TypeAdapter inside a function recompiles its Rust schema on every call; hoist it to module scope";
const DUMP_JSON_MSG: &str = "use '.model_dump_json()' instead of dumping to a dict and re-encoding JSON";
const VALIDATE_JSON_MSG: &str = "use '.model_validate_json()' directly instead of 'json.loads()' + 'model_validate()'";
const DYNAMIC_FIELD_CALLS: &[&str] = &[
    "now",
    "utcnow",
    "today",
    "uuid4",
    "uuid1",
    "uuid7",
    "time",
    "monotonic",
    "token_hex",
    "token_urlsafe",
];
const DYNAMIC_DEFAULT_MSG: &str =
    "Field(default={}()) evaluates once at class definition/import time instead of per instance; use default_factory=";
const BASE_SETTINGS: &[&str] = &["pydantic_settings.BaseSettings", "pydantic.BaseSettings"];
const BASE_SETTINGS_BINDINGS: &[&str] = &[
    "pydantic_settings",
    "pydantic",
    "pydantic_settings.BaseSettings",
    "pydantic.BaseSettings",
];
const SECRET_WORDS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "api_key",
    "access_token",
    "refresh_token",
    "auth_token",
    "private_key",
    "client_secret",
    "signing_secret",
    "webhook_secret",
];
const OPTIONAL_STR_SUFFIXES: &[&str] = &["Optional[str]", "Union[str,None]", "Union[None,str]"];
const OPTIONAL_STR_PREFIXES: &[&str] = &["Optional", "typing.Optional", "Union", "typing.Union"];

fn enclosing_function_info<'tree>(parsed: &ParsedFile, node: Node<'tree>) -> (Option<Node<'tree>>, FxHashSet<String>) {
    let mut immediate = None;
    let mut params = FxHashSet::default();
    let mut child = node;
    let mut parent = node.parent();
    while let Some(current) = parent {
        if current.kind() == "function_definition" && current.child_by_field_name("parameters") != Some(child) {
            if immediate.is_none() {
                immediate = Some(current);
            }
            params.extend(parameters(&parsed.text, current).into_keys());
        }
        child = current;
        parent = current.parent();
    }
    (immediate, params)
}

fn has_extra_dump_args(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return false;
    };
    let children = children(arguments)
        .into_iter()
        .filter(|child| child.kind() != "comment")
        .collect::<Vec<_>>();
    positional_arguments(&children).len() > 1 || keyword_values(parsed, &children).keys().any(|key| *key != "obj")
}

fn has_method(callee: &str, method: &str) -> bool {
    callee.contains('.') && tail(callee) == method
}

fn type_adapter_finding(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings) -> Option<Finding> {
    let (enclosing, params) = enclosing_function_info(parsed, call);
    let enclosing = enclosing?;
    if parameters(&parsed.text, enclosing).is_empty() && has_cache_decorator(parsed, enclosing, bindings) {
        return None;
    }
    if let Some(first) = call_arg_or_kw(parsed, call, "type", false)
        && subtree_nodes(first)
            .into_iter()
            .any(|node| node.kind() == "identifier" && params.contains(parsed.node_text(node)))
    {
        return None;
    }
    Some(finding(
        parsed,
        line_of(call),
        CHECK_ID,
        Severity::Warning,
        TYPE_ADAPTER_MSG,
    ))
}

fn dump_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    if has_extra_dump_args(parsed, call) {
        return None;
    }
    let inner = call_arg_or_kw(parsed, call, "obj", false)?;
    if inner.kind() == CALL && has_method(&callee(parsed, inner), "model_dump") {
        return Some(finding(
            parsed,
            line_of(call),
            CHECK_ID,
            Severity::Warning,
            DUMP_JSON_MSG,
        ));
    }
    None
}

fn validate_finding(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings) -> Option<Finding> {
    let inner = call_arg_or_kw(parsed, call, "obj", false)?;
    if inner.kind() != CALL {
        return None;
    }
    let inner_qualified = qualified_callee(&callee(parsed, inner), bindings)?;
    JSON_LOADS
        .contains(&inner_qualified.as_str())
        .then(|| finding(parsed, line_of(call), CHECK_ID, Severity::Warning, VALIDATE_JSON_MSG))
}

fn call_findings(
    parsed: &ParsedFile,
    bindings: &Bindings,
    has_adapter: bool,
    has_dump: bool,
    has_validate: bool,
) -> Vec<Finding> {
    let adapter_heads: FxHashSet<String> = if has_adapter {
        bindings
            .iter()
            .filter(|(_, target)| ADAPTER_BINDINGS.contains(&target.as_str()))
            .map(|(name, _)| name.clone())
            .collect()
    } else {
        FxHashSet::default()
    };
    let dump_heads: FxHashSet<String> = if has_dump {
        bindings
            .iter()
            .filter(|(_, target)| DUMP_BINDINGS.contains(&target.as_str()))
            .map(|(name, _)| name.clone())
            .collect()
    } else {
        FxHashSet::default()
    };
    if adapter_heads.is_empty() && dump_heads.is_empty() && !has_validate {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&[CALL]) {
        let raw = callee(parsed, call);
        let call_head = head(&raw);
        if adapter_heads.contains(call_head)
            && qualified_callee(&raw, bindings).as_deref() == Some(TYPE_ADAPTER)
            && let Some(found) = type_adapter_finding(parsed, call, bindings)
        {
            findings.push(found);
        }
        if dump_heads.contains(call_head)
            && qualified_callee(&raw, bindings).as_deref() == Some("json.dumps")
            && let Some(found) = dump_finding(parsed, call)
        {
            findings.push(found);
        }
        if has_validate
            && has_method(&raw, "model_validate")
            && let Some(found) = validate_finding(parsed, call, bindings)
        {
            findings.push(found);
        }
    }
    findings
}

fn field_default_node<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> Option<Node<'tree>> {
    let arguments = call.child_by_field_name("arguments")?;
    let args = children(arguments);
    if let Some(default) = keyword_values(parsed, &args).get("default") {
        return Some(*default);
    }
    positional_arguments(&args).first().copied()
}

fn dynamic_field_defaults(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    if !parsed.text.contains("Field(") {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&[CALL]) {
        let raw = callee(parsed, call);
        let qualified = qualified_callee(&raw, bindings);
        let target = qualified.as_deref().unwrap_or(raw.as_ref());
        if !matches!(target, "pydantic.Field" | "Field") {
            continue;
        }
        let Some(default) = field_default_node(parsed, call).filter(|node| node.kind() == CALL) else {
            continue;
        };
        let inner = callee(parsed, default);
        if DYNAMIC_FIELD_CALLS.contains(&tail(&inner)) {
            findings.push(finding(
                parsed,
                line_of(call),
                CHECK_ID,
                Severity::Error,
                DYNAMIC_DEFAULT_MSG.replacen("{}", &inner, 1),
            ));
        }
    }
    findings
}

fn is_secret_field(name: &str) -> bool {
    let lowered = name.to_lowercase();
    SECRET_WORDS.contains(&lowered.as_str()) || SECRET_WORDS.iter().any(|word| lowered.ends_with(&format!("_{word}")))
}

fn annotated_inner<'tree>(parsed: &ParsedFile, node: Node<'tree>) -> Option<Node<'tree>> {
    if node.kind() == "generic_type" {
        let nodes = children(node);
        if nodes.len() > 1 && tail(parsed.node_text(nodes[0])) == "Annotated" {
            return children(nodes[1]).first().copied();
        }
    }
    if node.kind() == "subscript" && tail(text(parsed, node.child_by_field_name("value"))) == "Annotated" {
        return field_children(node, "subscript").first().copied();
    }
    None
}

fn is_plain_str_type(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(mut current) = node else {
        return false;
    };
    loop {
        if matches!(current.kind(), "type" | "parenthesized_expression") && current.named_child_count() > 0 {
            let Some(inner) = current.named_child(0) else {
                return false;
            };
            current = inner;
        } else if let Some(inner) = annotated_inner(parsed, current) {
            current = inner;
        } else {
            break;
        }
    }
    let compact = parsed.node_text(current).split_whitespace().collect::<String>();
    let compact = compact.trim_matches(['(', ')']);
    if matches!(compact, "str" | "str|None" | "None|str") {
        return true;
    }
    if !OPTIONAL_STR_SUFFIXES.iter().any(|suffix| compact.ends_with(suffix)) {
        return false;
    }
    let Some(bracket) = compact.rfind('[') else {
        return false;
    };
    let prefix = &compact[..bracket];
    OPTIONAL_STR_PREFIXES.contains(&prefix) || prefix.ends_with(".Optional") || prefix.ends_with(".Union")
}

fn inherits_base_settings(parsed: &ParsedFile, definition: Node<'_>, bindings: &Bindings) -> bool {
    definition
        .child_by_field_name("superclasses")
        .map(children)
        .unwrap_or_default()
        .into_iter()
        .any(|base| {
            qualified_callee(parsed.node_text(base), bindings)
                .is_some_and(|qualified| BASE_SETTINGS.contains(&qualified.as_str()))
        })
}

fn secret_field_finding(parsed: &ParsedFile, statement: Node<'_>) -> Option<Finding> {
    let line = line_of(statement);
    let statement = if statement.kind() == "expression_statement" && statement.named_child_count() > 0 {
        statement.named_child(0).unwrap_or(statement)
    } else {
        statement
    };
    if statement.kind() != "assignment" {
        return None;
    }
    let left = statement.child_by_field_name("left")?;
    if left.kind() != "identifier" {
        return None;
    }
    let name = parsed.node_text(left);
    if !is_secret_field(name) || !is_plain_str_type(parsed, statement.child_by_field_name("type")) {
        return None;
    }
    Some(finding(
        parsed,
        line,
        CHECK_ID,
        Severity::Error,
        format!("secret field '{name}' on BaseSettings should use 'pydantic.SecretStr' instead of plain 'str'"),
    ))
}

fn settings_secret_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    if !bindings
        .values()
        .any(|target| BASE_SETTINGS_BINDINGS.contains(&target.as_str()))
    {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for definition in parsed.nodes_of(&["class_definition"]) {
        if !inherits_base_settings(parsed, definition, bindings) {
            continue;
        }
        let Some(body) = definition.child_by_field_name("body") else {
            continue;
        };
        for statement in children(body) {
            if let Some(found) = secret_field_finding(parsed, statement) {
                findings.push(found);
            }
        }
    }
    findings
}

pub fn check_pydantic_perf(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python || parsed.is_test {
        return Vec::new();
    }
    let has_adapter = parsed.text.contains("TypeAdapter") && parsed.text.contains("pydantic");
    let has_dump = parsed.text.contains("model_dump") && parsed.text.contains("dumps") && parsed.text.contains("json");
    let has_validate =
        parsed.text.contains("model_validate") && parsed.text.contains("loads") && parsed.text.contains("json");
    let has_settings =
        parsed.text.contains("BaseSettings") && parsed.text.contains("str") && parsed.text.contains("pydantic");
    let has_field = parsed.text.contains("Field(") && parsed.text.contains("pydantic");
    if !(has_adapter || has_dump || has_validate || has_settings || has_field) {
        return Vec::new();
    }
    let bindings = super::common::import_bindings(parsed);
    let mut findings = Vec::new();
    if (has_adapter || has_dump || has_validate) && parsed.has_kind(CALL) {
        findings.extend(call_findings(parsed, &bindings, has_adapter, has_dump, has_validate));
    }
    if has_settings && parsed.has_kind("class_definition") {
        findings.extend(settings_secret_findings(parsed, &bindings));
    }
    if has_field {
        findings.extend(dynamic_field_defaults(parsed, &bindings));
    }
    sorted(findings)
}
