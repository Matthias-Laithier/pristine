use crate::syntax::children_by_field;

use crate::checks::boundaries::backend::common::{
    Bindings, CALL, Finding, LazyLock, Node, PYDANTIC_CHECK_ID, ParsedFile, Targets, callee, children, error,
    keyword_values, line_of, positional_arguments, qualified_callee, tail, text, token_set,
};

static BASE_SETTINGS: LazyLock<Targets> =
    LazyLock::new(|| token_set("pydantic_settings.BaseSettings pydantic.BaseSettings"));
static BASE_SETTINGS_BINDINGS: LazyLock<Targets> =
    LazyLock::new(|| token_set("pydantic_settings pydantic pydantic_settings.BaseSettings pydantic.BaseSettings"));
static SECRET_WORDS: LazyLock<Targets> = LazyLock::new(|| {
    token_set(
        "password passwd secret api_key access_token refresh_token auth_token private_key \
         client_secret signing_secret webhook_secret",
    )
});
static OPTIONAL_STR_SUFFIXES: LazyLock<Targets> =
    LazyLock::new(|| token_set("Optional[str] Union[str,None] Union[None,str]"));
static OPTIONAL_STR_PREFIXES: LazyLock<Targets> =
    LazyLock::new(|| token_set("Optional typing.Optional Union typing.Union"));
static DYNAMIC_FIELD_CALLS: LazyLock<Targets> =
    LazyLock::new(|| token_set("now utcnow today uuid4 uuid1 uuid7 time monotonic token_hex token_urlsafe"));
const DYNAMIC_DEFAULT_MESSAGE: &str =
    "Field(default={}()) evaluates once at class definition/import time instead of per instance; use default_factory=";

pub fn settings_secret_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    if !bindings
        .values()
        .any(|target| BASE_SETTINGS_BINDINGS.contains(target.as_str()))
    {
        return Vec::new();
    }
    parsed
        .nodes_of(&["class_definition"])
        .into_iter()
        .filter(|definition| inherits_base_settings(parsed, *definition, bindings))
        .filter_map(|definition| definition.child_by_field_name("body"))
        .flat_map(children)
        .filter_map(|statement| secret_field_finding(parsed, statement))
        .collect()
}

fn inherits_base_settings(parsed: &ParsedFile, definition: Node<'_>, bindings: &Bindings) -> bool {
    let bases = definition
        .child_by_field_name("superclasses")
        .map(children)
        .unwrap_or_default();
    bases.into_iter().any(|base| {
        qualified_callee(parsed.node_text(base), bindings)
            .is_some_and(|qualified| BASE_SETTINGS.contains(qualified.as_str()))
    })
}

fn secret_field_finding(parsed: &ParsedFile, statement: Node<'_>) -> Option<Finding> {
    let line = line_of(statement);
    let statement = if statement.kind() == "expression_statement" && statement.named_child_count() > 0 {
        statement.named_child(0).unwrap_or(statement)
    } else {
        statement
    };
    let left = statement
        .child_by_field_name("left")
        .filter(|left| left.kind() == "identifier")?;
    let name = parsed.node_text(left);
    let plain = is_secret_field(name) && is_plain_str_type(parsed, statement.child_by_field_name("type"));
    if statement.kind() != "assignment" || !plain {
        return None;
    }
    let message =
        format!("secret field '{name}' on BaseSettings should use 'pydantic.SecretStr' instead of plain 'str'");
    Some(error(parsed, line, PYDANTIC_CHECK_ID, message))
}

fn is_secret_field(name: &str) -> bool {
    let lowered = name.to_lowercase();
    let suffix = |word: &&'static str| lowered.ends_with(&format!("_{word}"));
    SECRET_WORDS.contains(lowered.as_str()) || SECRET_WORDS.iter().any(suffix)
}

fn is_plain_str_type(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(mut current) = node else {
        return false;
    };
    while let Some(inner) = type_inner(parsed, current) {
        current = inner;
    }
    let compact = parsed.node_text(current).split_whitespace().collect::<String>();
    let compact = compact.trim_matches(['(', ')']);
    matches!(compact, "str" | "str|None" | "None|str") || is_optional_str(compact)
}

fn is_optional_str(compact: &str) -> bool {
    let optional = OPTIONAL_STR_SUFFIXES.iter().any(|suffix| compact.ends_with(suffix));
    let prefix = compact.rfind('[').map(|bracket| &compact[..bracket]);
    let named = prefix.is_some_and(|prefix| {
        OPTIONAL_STR_PREFIXES.contains(prefix) || prefix.ends_with(".Optional") || prefix.ends_with(".Union")
    });
    optional && named
}

fn type_inner<'tree>(parsed: &ParsedFile, node: Node<'tree>) -> Option<Node<'tree>> {
    if matches!(node.kind(), "type" | "parenthesized_expression") {
        return node.named_child(0);
    }
    if node.kind() == "generic_type" {
        let nodes = children(node);
        let annotated = nodes.len() > 1 && tail(parsed.node_text(nodes[0])) == "Annotated";
        return annotated.then(|| children(nodes[1]).first().copied()).flatten();
    }
    let value = node.child_by_field_name("value");
    (node.kind() == "subscript" && tail(text(parsed, value)) == "Annotated")
        .then(|| children_by_field(node, "subscript").first().copied())
        .flatten()
}

pub fn dynamic_field_defaults(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    if !parsed.text.contains("Field(") {
        return Vec::new();
    }
    parsed
        .nodes_of(&[CALL])
        .into_iter()
        .filter_map(|call| dynamic_field_finding(parsed, call, bindings))
        .collect()
}

fn dynamic_field_finding(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings) -> Option<Finding> {
    let raw = callee(parsed, call);
    let target = qualified_callee(&raw, bindings);
    if !matches!(target.as_deref().unwrap_or(raw.as_ref()), "pydantic.Field" | "Field") {
        return None;
    }
    let default = field_default_node(parsed, call).filter(|node| node.kind() == CALL)?;
    let inner = callee(parsed, default);
    if !DYNAMIC_FIELD_CALLS.contains(tail(&inner)) {
        return None;
    }
    Some(error(
        parsed,
        line_of(call),
        PYDANTIC_CHECK_ID,
        DYNAMIC_DEFAULT_MESSAGE.replacen("{}", &inner, 1),
    ))
}

fn field_default_node<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> Option<Node<'tree>> {
    let args = call.child_by_field_name("arguments").map(children).unwrap_or_default();
    if let Some(default) = keyword_values(parsed, &args).get("default") {
        return Some(*default);
    }
    positional_arguments(&args).first().copied()
}
