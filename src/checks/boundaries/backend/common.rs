use std::borrow::Cow;

use crate::syntax::named_children;
use crate::syntax::parsing::subtree_nodes;

pub use crate::clients::syntax::{import_bindings, qualified_callee};
pub use crate::reports::findings::{Finding, Severity};
pub use crate::syntax::{Language, ParsedFile, line_of};
pub use rustc_hash::{FxHashMap, FxHashSet};
pub use std::sync::LazyLock;
pub use tree_sitter::Node;

pub type Bindings = FxHashMap<String, String>;
pub type Names<'a> = FxHashSet<&'a str>;
pub type Heads = FxHashSet<String>;
pub type Targets = FxHashSet<&'static str>;
pub type Keywords<'a, 'tree> = FxHashMap<&'a str, Node<'tree>>;

pub const RESOURCES_CHECK_ID: &str = "SAFE-28";
pub const CACHES_CHECK_ID: &str = "SAFE-29";
pub const FASTAPI_CHECK_ID: &str = "SAFE-30";
pub const SQLALCHEMY_CHECK_ID: &str = "SAFE-31";
pub const LOOPS_CHECK_ID: &str = "SAFE-32";
pub const PYDANTIC_CHECK_ID: &str = "SAFE-33";
pub const FUNCTION: &str = "function_definition";
pub const DECORATED: &str = "decorated_definition";
pub const CALL: &str = "call";
pub const COMMENT: &str = "comment";
pub const SCOPE_BREAK: &[&str] = &["function_definition", "lambda"];
pub const PY_SCOPE_BREAK: &[&str] = &["function_definition", "lambda", "class_definition"];

pub fn text<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> &'a str {
    parsed.text_of(node).unwrap_or("")
}
pub fn children(node: Node<'_>) -> Vec<Node<'_>> {
    named_children(node)
}
pub fn callee<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Cow<'a, str> {
    crate::syntax::calls::callee_of(&parsed.text, call)
}
pub fn token_set(tokens: &'static str) -> Targets {
    tokens.split_whitespace().collect()
}
pub fn mentions(haystack: &str, tokens: &[&str]) -> bool {
    tokens.iter().any(|token| haystack.contains(token))
}
pub fn head(callee: &str) -> &str {
    callee.split('.').next().unwrap_or("")
}
pub fn tail(callee: &str) -> &str {
    callee.rsplit('.').next().unwrap_or("")
}
pub fn arguments_without_comments(call: Node<'_>) -> Vec<Node<'_>> {
    arguments(call)
        .into_iter()
        .filter(|node| node.kind() != COMMENT)
        .collect()
}
fn arguments(call: Node<'_>) -> Vec<Node<'_>> {
    call.child_by_field_name("arguments").map(children).unwrap_or_default()
}
pub fn decorator_expr(decorator: Node<'_>) -> Option<Node<'_>> {
    decorator.named_child(0)
}
pub fn expr_callee<'a>(parsed: &'a ParsedFile, expr: Node<'_>) -> Cow<'a, str> {
    if expr.kind() == CALL {
        callee(parsed, expr)
    } else {
        Cow::Borrowed(parsed.node_text(expr))
    }
}
pub fn prefixes(target: &'static str) -> impl Iterator<Item = &'static str> {
    target
        .match_indices('.')
        .map(move |(index, _)| &target[..index])
        .chain([target])
}
pub fn heads_for(bindings: &Bindings, targets: &Targets) -> Heads {
    let bound = bindings.iter().filter(|(_, target)| targets.contains(target.as_str()));
    bound.map(|(name, _)| name.clone()).collect()
}
pub fn imports_under(bindings: &Bindings, root: &str) -> bool {
    bindings
        .values()
        .any(|target| target == root || target.strip_prefix(root).is_some_and(|rest| rest.starts_with('.')))
}
pub fn keyword_values<'a, 'tree>(parsed: &'a ParsedFile, arguments: &[Node<'tree>]) -> Keywords<'a, 'tree> {
    arguments
        .iter()
        .filter(|argument| argument.kind() == "keyword_argument")
        .map(|argument| {
            let name = text(parsed, argument.child_by_field_name("name"));
            (name, argument.child_by_field_name("value").unwrap_or(*argument))
        })
        .collect()
}
pub fn positional_arguments<'tree>(arguments: &[Node<'tree>]) -> Vec<Node<'tree>> {
    arguments
        .iter()
        .copied()
        .filter(|argument| argument.kind() != "keyword_argument")
        .collect()
}
pub fn call_arg_or_kw<'tree>(
    parsed: &ParsedFile,
    call: Node<'tree>,
    key: &str,
    prefer_kw: bool,
) -> Option<Node<'tree>> {
    let arguments = arguments_without_comments(call);
    let keyword = keyword_values(parsed, &arguments).get(key).copied();
    if prefer_kw && keyword.is_some() {
        return keyword;
    }
    positional_arguments(&arguments).first().copied().or(keyword)
}
pub fn is_attr_name(node: Node<'_>) -> bool {
    node.parent()
        .is_some_and(|parent| parent.kind() == "attribute" && parent.child_by_field_name("attribute") == Some(node))
}
pub fn type_names<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> Names<'a> {
    let Some(node) = node else {
        return Names::default();
    };
    let identifiers = subtree_nodes(node).into_iter();
    identifiers
        .filter(|child| child.kind() == "identifier" && !is_attr_name(*child))
        .map(|name| parsed.node_text(name))
        .collect()
}
pub fn param_name<'a>(parsed: &'a ParsedFile, param: Node<'_>) -> &'a str {
    if let Some(name) = param.child_by_field_name("name") {
        return parsed.node_text(name);
    }
    if param.kind() != "typed_parameter" {
        return "";
    }
    text(
        parsed,
        children(param).into_iter().find(|child| child.kind() == "identifier"),
    )
}
pub fn arg_targets<'a>(
    parsed: &'a ParsedFile,
    call: Node<'_>,
    kinds: &[&str],
    allowed: Option<&Names<'a>>,
) -> Vec<&'a str> {
    let names = arguments(call)
        .into_iter()
        .filter_map(|argument| arg_target(parsed, argument, kinds));
    names
        .filter(|name| allowed.is_none_or(|allowed| allowed.contains(name)))
        .collect()
}
fn arg_target<'a>(parsed: &'a ParsedFile, argument: Node<'_>, kinds: &[&str]) -> Option<&'a str> {
    let value = if argument.kind() == "keyword_argument" {
        argument.child_by_field_name("value")
    } else {
        Some(argument)
    }?;
    kinds.contains(&value.kind()).then(|| parsed.node_text(value))
}
pub fn attribute_call<'a>(parsed: &'a ParsedFile, call: Node<'a>) -> Option<(Node<'a>, &'a str)> {
    let function = call
        .child_by_field_name("function")
        .filter(|function| function.kind() == "attribute")?;
    let method = text(parsed, function.child_by_field_name("attribute"));
    Some((function, method))
}
pub fn error(parsed: &ParsedFile, line: usize, check_id: &str, message: impl Into<String>) -> Finding {
    Finding::code(parsed.path.clone(), line, check_id, Severity::Error, message)
}
pub fn warning(parsed: &ParsedFile, line: usize, check_id: &str, message: impl Into<String>) -> Finding {
    Finding::code(parsed.path.clone(), line, check_id, Severity::Warning, message)
}
pub fn sorted(mut findings: Vec<Finding>) -> Vec<Finding> {
    if findings.len() > 1 {
        findings.sort_by_key(|finding| finding.line);
    }
    findings
}
pub fn unwrap_expr(node: Option<Node<'_>>) -> Option<Node<'_>> {
    let node = node?;
    if matches!(node.kind(), "await" | "parenthesized_expression") {
        return unwrap_expr(node.named_child(0));
    }
    Some(node)
}
pub fn string_content(parsed: &ParsedFile, node: Node<'_>) -> String {
    children(node)
        .into_iter()
        .filter(|child| child.kind() == "string_content")
        .map(|child| parsed.node_text(child))
        .collect()
}
