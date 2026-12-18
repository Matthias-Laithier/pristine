use std::borrow::Cow;

use regex::Regex;

use super::super::common::{
    Bindings, CALL, DECORATED, LazyLock, Node, ParsedFile, Targets, call_arg_or_kw, children, decorator_expr,
    expr_callee, keyword_values, positional_arguments, qualified_callee, token_set,
};

pub(super) static CACHE_DECORATORS: LazyLock<Targets> =
    LazyLock::new(|| token_set("functools.cache functools.lru_cache"));
pub(super) static CACHE_BINDINGS: LazyLock<Targets> =
    LazyLock::new(|| token_set("functools functools.cache functools.lru_cache"));
pub(super) static CLASSMETHODS: LazyLock<Targets> = LazyLock::new(|| token_set("classmethod builtins.classmethod"));
pub(super) static STATIC_OR_CLASS: LazyLock<Targets> =
    LazyLock::new(|| token_set("staticmethod builtins.staticmethod classmethod builtins.classmethod"));
pub(super) static NON_PARAM_KINDS: LazyLock<Targets> =
    LazyLock::new(|| token_set("positional_separator keyword_separator comment"));

static DECIMAL_NUMBER: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"^[+-]?(?:[0-9](?:_?[0-9])*(?:\.(?:[0-9](?:_?[0-9])*)?)?|\.[0-9](?:_?[0-9])*)(?:[eE][+-]?[0-9](?:_?[0-9])*)?$",
    )
    .ok()
});
static BASED_NUMBER: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"^[+-]?0(?:[xX][0-9a-fA-F](?:_?[0-9a-fA-F])*|[oO][0-7](?:_?[0-7])*|[bB][01](?:_?[01])*)$").ok()
});

pub(super) fn decorator_target<'a, 'tree>(
    parsed: &'a ParsedFile,
    decorator: Node<'tree>,
) -> (Option<Node<'tree>>, Cow<'a, str>) {
    let Some(expr) = decorator_expr(decorator) else {
        return (None, Cow::Borrowed(""));
    };
    (Some(expr), expr_callee(parsed, expr))
}

pub(super) fn maxsize_arg<'tree>(parsed: &ParsedFile, arguments: &[Node<'tree>]) -> Option<Node<'tree>> {
    let keywords = keyword_values(parsed, arguments);
    let mut maxsize = keywords
        .get("maxsize")
        .copied()
        .or_else(|| positional_arguments(arguments).first().copied());
    while let Some(node) = maxsize.filter(|node| node.kind() == "parenthesized_expression") {
        maxsize = node.named_child(0);
    }
    maxsize
}

pub(super) fn literal_number(parsed: &ParsedFile, node: Node<'_>) -> Option<f64> {
    let value = parsed.node_text(node).trim();
    match value {
        "True" => Some(1.0),
        "False" => Some(0.0),
        _ if number_matches(&DECIMAL_NUMBER, value) => value.replace('_', "").parse().ok(),
        _ if number_matches(&BASED_NUMBER, value) => based_number(value),
        _ => None,
    }
}

fn number_matches(pattern: &LazyLock<Option<Regex>>, value: &str) -> bool {
    pattern.as_ref().is_some_and(|pattern| pattern.is_match(value))
}

fn based_number(value: &str) -> Option<f64> {
    let (sign, unsigned) = match value.strip_prefix('-') {
        Some(unsigned) => (-1.0, unsigned),
        None => (1.0, value.strip_prefix('+').unwrap_or(value)),
    };
    let radix = match unsigned.as_bytes().get(1)? {
        b'x' | b'X' => 16,
        b'o' | b'O' => 8,
        b'b' | b'B' => 2,
        _ => return None,
    };
    let total = unsigned[2..]
        .chars()
        .filter(|digit| *digit != '_')
        .try_fold(0.0, |total: f64, digit| {
            Some(total * f64::from(radix) + f64::from(digit.to_digit(radix)?))
        });
    total.map(|total| sign * total)
}

pub(super) fn has_decorator(parsed: &ParsedFile, decorated: Node<'_>, names: &Targets) -> bool {
    let decorators = children(decorated)
        .into_iter()
        .filter(|child| child.kind() == "decorator");
    decorators.into_iter().any(|child| {
        let (_, raw) = decorator_target(parsed, child);
        names.contains(raw.as_ref())
    })
}

pub(super) fn parameter_count(parsed: &ParsedFile, decorated: Node<'_>, function: Node<'_>) -> usize {
    let Some(parameters) = function.child_by_field_name("parameters") else {
        return 0;
    };
    let params = children(parameters)
        .into_iter()
        .filter(|child| !NON_PARAM_KINDS.contains(child.kind()))
        .count();
    params.saturating_sub(usize::from(has_decorator(parsed, decorated, &CLASSMETHODS)))
}

pub fn has_cache_decorator(parsed: &ParsedFile, function: Node<'_>, bindings: &Bindings) -> bool {
    let Some(parent) = function.parent().filter(|parent| parent.kind() == DECORATED) else {
        return false;
    };
    let decorators = children(parent).into_iter().filter(|child| child.kind() == "decorator");
    decorators
        .filter_map(decorator_expr)
        .any(|expr| is_cache_decorator(parsed, expr, bindings))
}

fn is_cache_decorator(parsed: &ParsedFile, expr: Node<'_>, bindings: &Bindings) -> bool {
    match qualified_callee(&expr_callee(parsed, expr), bindings).as_deref() {
        Some("functools.cache") => true,
        Some("functools.lru_cache") => !is_zero_maxsize(parsed, expr),
        _ => false,
    }
}

fn is_zero_maxsize(parsed: &ParsedFile, expr: Node<'_>) -> bool {
    if expr.kind() != CALL {
        return false;
    }
    let maxsize = call_arg_or_kw(parsed, expr, "maxsize", true);
    maxsize.is_some_and(|node| matches!(parsed.node_text(node).trim_matches(['(', ')', ' ']), "0" | "False"))
}
