use crate::syntax::parsing::owned_nodes;

use crate::checks::boundaries::backend::common::{
    Bindings, CALL, COMMENT, FASTAPI_CHECK_ID, FUNCTION, Finding, FxHashSet, LazyLock, Names, Node, ParsedFile,
    SCOPE_BREAK, Targets, callee, children, line_of, param_name, qualified_callee, tail, token_set, type_names,
    warning,
};

pub static LEGACY_PARAM_FUNCS: LazyLock<Targets> =
    LazyLock::new(|| token_set("Depends Query Body Path Header Cookie Form File"));
pub static LEGACY_TEXT: &[&str] = &["Depends", "Query", "Body", "Path", "Header", "Cookie", "Form", "File"];
static UPLOAD_GUARDS: LazyLock<Targets> = LazyLock::new(|| token_set("max_size content-length content_length"));

const LEGACY_MESSAGE: &str = "legacy FastAPI default-argument syntax '= {name}(...)'; use Annotated[T, {name}(...)]";

pub struct ParamInfo<'a, 'tree> {
    pub name: &'a str,
    pub types: Names<'a>,
    pub default: Option<Node<'tree>>,
}

pub fn parameter_info<'a, 'tree>(parsed: &'a ParsedFile, function: Node<'tree>) -> Vec<ParamInfo<'a, 'tree>> {
    let parameters = function
        .child_by_field_name("parameters")
        .map(children)
        .unwrap_or_default();
    parameters
        .into_iter()
        .map(|param| ParamInfo {
            name: param_name(parsed, param),
            types: type_names(parsed, param.child_by_field_name("type")),
            default: param.child_by_field_name("value"),
        })
        .collect()
}

pub fn param_names<'a>(params: &[ParamInfo<'a, '_>], type_name: &str) -> Names<'a> {
    params
        .iter()
        .filter(|param| !param.name.is_empty() && param.types.contains(type_name))
        .map(|param| param.name)
        .collect()
}

pub fn legacy_param_findings(parsed: &ParsedFile, params: &[ParamInfo<'_, '_>], bindings: &Bindings) -> Vec<Finding> {
    let mut findings = Vec::new();
    for param in params {
        let Some(default) = param.default.filter(|default| default.kind() == CALL) else {
            continue;
        };
        let qualified = qualified_callee(&callee(parsed, default), bindings).unwrap_or_default();
        let name = tail(&qualified);
        if !qualified.starts_with("fastapi.") || !LEGACY_PARAM_FUNCS.contains(name) {
            continue;
        }
        let message = LEGACY_MESSAGE.replace("{name}", name);
        findings.push(warning(parsed, line_of(default), FASTAPI_CHECK_ID, message));
    }
    findings
}

fn is_depends_param(param: &ParamInfo<'_, '_>, bindings: &Bindings, parsed: &ParsedFile) -> bool {
    let default = param.default.filter(|default| default.kind() == CALL);
    let qualified = default.map(|default| qualified_callee(&callee(parsed, default), bindings));
    let qualified = qualified.flatten().unwrap_or_default();
    param.types.contains("Depends") || (qualified.starts_with("fastapi.") && tail(&qualified) == "Depends")
}

pub fn depends_helper_findings(parsed: &ParsedFile, bindings: &Bindings, route_ids: &FxHashSet<usize>) -> Vec<Finding> {
    if !parsed.text.contains("Depends") {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for function in parsed.nodes_of(&[FUNCTION]) {
        if route_ids.contains(&function.start_byte()) {
            continue;
        }
        let params = parameter_info(parsed, function);
        let helper = params.iter().any(|param| is_depends_param(param, bindings, parsed));
        if helper {
            findings.extend(legacy_param_findings(parsed, &params, bindings));
        }
    }
    findings
}

pub fn is_unbounded_upload_read(parsed: &ParsedFile, args: Option<Node<'_>>) -> bool {
    let Some(args) = args else {
        return false;
    };
    let items: Vec<_> = children(args)
        .into_iter()
        .filter(|child| child.kind() != COMMENT)
        .collect();
    let [first] = items.as_slice() else {
        return items.is_empty();
    };
    let value = first.child_by_field_name("value").unwrap_or(*first);
    parsed.node_text(value).trim_matches(['(', ')', ' ']) == "-1"
}

fn is_upload_guard_node(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if node.kind() == "identifier" {
        let name = parsed.node_text(node);
        return name.starts_with("MAX_") || UPLOAD_GUARDS.iter().any(|guard| name.to_lowercase().contains(*guard));
    }
    if node.kind() != "string" {
        return false;
    }
    let value = parsed.node_text(node).to_lowercase();
    UPLOAD_GUARDS.iter().any(|guard| value.contains(*guard))
}

pub fn has_upload_guard(parsed: &ParsedFile, body: Node<'_>) -> bool {
    owned_nodes(body, SCOPE_BREAK)
        .into_iter()
        .any(|node| is_upload_guard_node(parsed, node))
}
