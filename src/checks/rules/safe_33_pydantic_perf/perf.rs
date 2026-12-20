use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_scopes::parameters;

use super::secrets::{dynamic_field_defaults, settings_secret_findings};
use crate::checks::boundaries::backend::common::{
    Bindings, CALL, FUNCTION, Finding, Heads, Language, LazyLock, Node, PYDANTIC_CHECK_ID, ParsedFile, Targets,
    arguments_without_comments, call_arg_or_kw, callee, head, heads_for, import_bindings, keyword_values, line_of,
    positional_arguments, qualified_callee, sorted, tail, token_set, warning,
};
use crate::checks::boundaries::backend::decorators::has_cache_decorator;

const TYPE_ADAPTER: &str = "pydantic.TypeAdapter";
const ADAPTER_TOKENS: &str = "pydantic pydantic.TypeAdapter";
static ADAPTERS: LazyLock<Targets> = LazyLock::new(|| token_set(ADAPTER_TOKENS));
static DUMPS: LazyLock<Targets> = LazyLock::new(|| token_set("json json.dumps"));
static JSON_LOADS: LazyLock<Targets> = LazyLock::new(|| token_set("json.loads orjson.loads"));

const TYPE_ADAPTER_MESSAGE: &str =
    "constructing TypeAdapter inside a function recompiles its Rust schema on every call; hoist it to module scope";
const DUMP_JSON_MESSAGE: &str = "use '.model_dump_json()' instead of dumping to a dict and re-encoding JSON";
const VALIDATE_JSON_MESSAGE: &str =
    "use '.model_validate_json()' directly instead of 'json.loads()' + 'model_validate()'";

pub fn check_pydantic_perf(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python || parsed.is_test {
        return Vec::new();
    }
    let text = &parsed.text;
    let adapter = text.contains("TypeAdapter") && text.contains("pydantic");
    let dump = text.contains("model_dump") && text.contains("dumps") && text.contains("json");
    let validate = text.contains("model_validate") && text.contains("loads") && text.contains("json");
    let settings = text.contains("BaseSettings") && text.contains("str") && text.contains("pydantic");
    let field = text.contains("Field(") && text.contains("pydantic");
    if !(adapter || dump || validate || settings || field) {
        return Vec::new();
    }
    let bindings = import_bindings(parsed);
    let mut findings = Vec::new();
    if (adapter || dump || validate) && parsed.has_kind(CALL) {
        findings.extend(call_findings(parsed, &bindings, validate));
    }
    if settings && parsed.has_kind("class_definition") {
        findings.extend(settings_secret_findings(parsed, &bindings));
    }
    if field {
        findings.extend(dynamic_field_defaults(parsed, &bindings));
    }
    sorted(findings)
}

pub fn call_findings(parsed: &ParsedFile, bindings: &Bindings, has_validate: bool) -> Vec<Finding> {
    let adapter_heads = heads_for(bindings, &ADAPTERS);
    let dump_heads = heads_for(bindings, &DUMPS);
    if adapter_heads.is_empty() && dump_heads.is_empty() && !has_validate {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&[CALL]) {
        let raw = callee(parsed, call);
        let call_head = head(&raw);
        let qualified = qualified_callee(&raw, bindings);
        if adapter_heads.contains(call_head) && qualified.as_deref() == Some(TYPE_ADAPTER) {
            findings.extend(type_adapter_finding(parsed, call, bindings));
        }
        if dump_heads.contains(call_head) && qualified.as_deref() == Some("json.dumps") {
            findings.extend(dump_finding(parsed, call));
        }
        if has_validate && has_method(&raw, "model_validate") {
            findings.extend(validate_finding(parsed, call, bindings));
        }
    }
    findings
}

fn type_adapter_finding(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings) -> Option<Finding> {
    let (enclosing, params) = enclosing_function_info(parsed, call);
    let enclosing = enclosing?;
    if parameters(&parsed.text, enclosing).is_empty() && has_cache_decorator(parsed, enclosing, bindings) {
        return None;
    }
    let type_argument = call_arg_or_kw(parsed, call, "type", false);
    let is_parameter = type_argument.is_some_and(|first| {
        subtree_nodes(first)
            .into_iter()
            .any(|node| node.kind() == "identifier" && params.contains(parsed.node_text(node)))
    });
    (!is_parameter).then(|| warning(parsed, line_of(call), PYDANTIC_CHECK_ID, TYPE_ADAPTER_MESSAGE))
}

fn dump_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    if has_extra_dump_args(parsed, call) {
        return None;
    }
    let inner = call_arg_or_kw(parsed, call, "obj", false).filter(|inner| inner.kind() == CALL)?;
    has_method(&callee(parsed, inner), "model_dump")
        .then(|| warning(parsed, line_of(call), PYDANTIC_CHECK_ID, DUMP_JSON_MESSAGE))
}

fn has_extra_dump_args(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let args = arguments_without_comments(call);
    positional_arguments(&args).len() > 1 || keyword_values(parsed, &args).keys().any(|key| *key != "obj")
}

fn validate_finding(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings) -> Option<Finding> {
    let inner = call_arg_or_kw(parsed, call, "obj", false).filter(|inner| inner.kind() == CALL)?;
    let loaded = qualified_callee(&callee(parsed, inner), bindings)?;
    JSON_LOADS
        .contains(loaded.as_str())
        .then(|| warning(parsed, line_of(call), PYDANTIC_CHECK_ID, VALIDATE_JSON_MESSAGE))
}

fn has_method(callee: &str, method: &str) -> bool {
    callee.contains('.') && tail(callee) == method
}

fn enclosing_function_info<'tree>(parsed: &ParsedFile, node: Node<'tree>) -> (Option<Node<'tree>>, Heads) {
    let mut immediate = None;
    let mut params = Heads::default();
    let mut child = node;
    let mut parent = node.parent();
    while let Some(current) = parent {
        if current.kind() == FUNCTION && current.child_by_field_name("parameters") != Some(child) {
            immediate = immediate.or(Some(current));
            params.extend(parameters(&parsed.text, current).into_keys());
        }
        child = current;
        parent = current.parent();
    }
    (immediate, params)
}
