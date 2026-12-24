use super::{
    CHECK_ID, FUNCTION_KINDS, Finding, JSX_LANGUAGES, JSX_OPENING_KINDS, KEY_FIX, MIN_MAP_PARAMS, Node, ParsedFile,
    RANDOM_KEY_CALLEES, RANDOM_KEY_PREFIX, RANDOM_KEY_SUFFIX, ScriptContext, Severity, callee_text, check_finding,
    is_eligible, jsx_attr, named_children, owned_nodes,
};
fn second_param_name<'a>(parsed: &'a ParsedFile, callback: Node<'_>) -> Option<&'a str> {
    let params = callback.child_by_field_name("parameters")?;
    if params.named_child_count() < MIN_MAP_PARAMS {
        return None;
    }
    let parameter = params.named_child(1)?;
    match parameter.kind() {
        "identifier" => Some(parsed.node_text(parameter)),
        "assignment_pattern" => parameter
            .child_by_field_name("left")
            .filter(|left| left.kind() == "identifier")
            .map(|left| parsed.node_text(left)),
        "required_parameter" | "optional_parameter" => parameter
            .child_by_field_name("pattern")
            .filter(|pattern| pattern.kind() == "identifier")
            .map(|pattern| parsed.node_text(pattern)),
        _ => None,
    }
}

fn map_callback<'a>(parsed: &ParsedFile, call: Node<'a>) -> Option<Node<'a>> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "member_expression" {
        return None;
    }
    if parsed.text_of(function.child_by_field_name("property")) != Some("map") {
        return None;
    }
    let args = call.child_by_field_name("arguments")?;
    if args.named_child_count() == 0 {
        return None;
    }
    let first = args.named_child(0)?;
    matches!(first.kind(), "arrow_function" | "function_expression").then_some(first)
}

fn identifier_is_index(parsed: &ParsedFile, node: Option<Node<'_>>, index_name: &str) -> bool {
    node.is_some_and(|node| node.kind() == "identifier" && parsed.node_text(node) == index_name)
}

fn index_key_value(parsed: &ParsedFile, value: Option<Node<'_>>, index_name: &str) -> bool {
    let Some(value) = value.filter(|value| value.kind() == "jsx_expression" && value.named_child_count() == 1) else {
        return false;
    };
    let Some(inner) = value.named_child(0) else {
        return false;
    };
    match inner.kind() {
        "identifier" => parsed.node_text(inner) == index_name,
        "template_string" => {
            let substitutions: Vec<Node<'_>> = named_children(inner)
                .into_iter()
                .filter(|child| child.kind() == "template_substitution")
                .collect();
            !substitutions.is_empty()
                && substitutions.iter().all(|substitution| {
                    substitution.named_child_count() == 1
                        && identifier_is_index(parsed, substitution.named_child(0), index_name)
                })
        }
        "call_expression" => {
            parsed.text_of(inner.child_by_field_name("function")) == Some("String")
                && inner.child_by_field_name("arguments").is_some_and(|args| {
                    args.named_child_count() == 1 && identifier_is_index(parsed, args.named_child(0), index_name)
                })
        }
        _ => false,
    }
}
fn has_random_token(text: &str) -> bool {
    ["random", "uuid", "nanoid", "Date.now"]
        .iter()
        .any(|token| text.contains(token))
}
fn random_key_findings(parsed: &ParsedFile, context: &ScriptContext<'_>) -> Vec<Finding> {
    if !has_random_token(&parsed.text) {
        return Vec::new();
    }
    context
        .jsx_openings()
        .iter()
        .filter_map(|element| {
            let value = jsx_attr(parsed, *element, "key")?;
            if value.kind() != "jsx_expression" || value.named_child_count() != 1 {
                return None;
            }
            let inner = value.named_child(0).filter(|node| node.kind() == "call_expression")?;
            let callee = callee_text(parsed, inner);
            RANDOM_KEY_CALLEES.contains(callee.as_ref()).then(|| {
                check_finding!(
                    parsed,
                    *element,
                    Severity::Error,
                    format!("{RANDOM_KEY_PREFIX}{callee}{RANDOM_KEY_SUFFIX}")
                )
            })
        })
        .collect()
}
fn callback_findings(parsed: &ParsedFile, callback: Node<'_>, index_name: &str) -> Vec<Finding> {
    let Some(body) = callback.child_by_field_name("body") else {
        return Vec::new();
    };
    std::iter::once(body)
        .chain(owned_nodes(body, FUNCTION_KINDS))
        .filter(|node| JSX_OPENING_KINDS.contains(&node.kind()))
        .filter(|element| index_key_value(parsed, jsx_attr(parsed, *element, "key"), index_name))
        .map(|element| {
            check_finding!(
                parsed,
                element,
                Severity::Error,
                format!("uses array index '{index_name}' as React key; {KEY_FIX}")
            )
        })
        .collect()
}

fn index_key_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        let Some(callback) = map_callback(parsed, call) else {
            continue;
        };
        let Some(index_name) = second_param_name(parsed, callback) else {
            continue;
        };
        findings.extend(callback_findings(parsed, callback, index_name));
    }
    findings
}
pub fn check_index_keys(parsed: &ParsedFile) -> Vec<Finding> {
    let text = &parsed.text;
    if !is_eligible(parsed, JSX_LANGUAGES, false)
        || !text.contains("key")
        || !text.contains('<')
        || (!text.contains(".map") && !has_random_token(text))
    {
        return Vec::new();
    }
    let context = ScriptContext::new(parsed);
    if !context.has_jsx() {
        return Vec::new();
    }
    let mut findings = Vec::new();
    if text.contains(".map") {
        findings.extend(index_key_findings(parsed));
    }
    findings.extend(random_key_findings(parsed, &context));
    if findings.len() > 1 {
        findings.sort_by_key(|finding| finding.line);
    }
    findings
}
