use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::super::common::{dotted_name, field_children, named_children, python_string_value};
use crate::files::path_roles::{TEST_FILE_NAME, holds_test_material};
use crate::imports::barrels::is_pure_barrel;
use crate::imports::edges::SourceFile;
use crate::imports::python_statements::parse_python_ast;
use crate::syntax::node_text;

const HTTP_METHODS: &[&str] = &["get", "post", "put", "patch", "delete"];
const LEGACY_ROUTE_MARKERS: &[&str] = &[".get(", ".post(", ".put(", ".patch(", ".delete(", ".api_route("];

static ROUTE_DECORATOR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"@[ \t\x0c]*(?:\(|[\w. \t\x0c]*(?:\\|\.[ \t\x0c]*(?:get|post|put|patch|delete|api_route)[ \t\x0c]*\()|[^\n(]*[^\x00-\x7f])",
    )
    .expect("valid route decorator regex")
});
static PARAM_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:\$\{[^}]+\}|\{[^}]+\}|\[[^\]]+\])").expect("valid route parameter regex"));
static REPEATED_SLASH_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/+").expect("valid repeated slash regex"));

pub(super) type Route = (String, String, String, usize);

#[derive(Debug, Clone, Default)]
pub(super) struct PyFacts {
    pub routers: BTreeMap<String, (usize, String)>,
    pub routes: Vec<Route>,
    pub has_include: bool,
    pub mounts: Vec<(String, String)>,
    pub imports: BTreeMap<String, (usize, Option<String>)>,
    pub settings: BTreeMap<String, (usize, String)>,
}

pub(super) fn has_py_signal(text: &str) -> bool {
    if text.contains("APIRouter") || text.contains("include_router") || text.contains("BaseSettings") {
        return true;
    }
    ROUTE_DECORATOR_RE.is_match(text) && LEGACY_ROUTE_MARKERS.iter().any(|marker| text.contains(marker))
}

pub(super) fn norm_route(parts: &[&str]) -> String {
    let joined = parts
        .iter()
        .filter(|part| !part.is_empty())
        .map(|part| part.split('?').next().unwrap_or("").trim_matches('/'))
        .collect::<Vec<_>>()
        .join("/");
    let parameters = PARAM_RE.replace_all(&joined, "{}");
    let rooted = format!("/{parameters}");
    let collapsed = REPEATED_SLASH_RE.replace_all(&rooted, "/");
    let trimmed = collapsed.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

fn path_parts(path: &str) -> Vec<String> {
    path.split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .map(str::to_string)
        .collect()
}

fn without_suffix(path: &str) -> String {
    crate::imports::paths::splitext(path).0.to_string()
}

pub(super) fn file_router_prefix(path: &str) -> Option<String> {
    const MARKER: &str = "/routers/api/";
    let normalized = format!("/{}", path.trim_start_matches('/'));
    if let Some((_, tail)) = normalized.split_once(MARKER) {
        let mut parts = path_parts(&without_suffix(tail));
        if parts.last().is_some_and(|part| part == "route") {
            parts.pop();
        }
        let mut route_parts = vec!["api".to_string()];
        route_parts.extend(parts);
        let refs: Vec<&str> = route_parts.iter().map(String::as_str).collect();
        return Some(norm_route(&refs));
    }
    let parts = path_parts(path);
    let dynamic = parts.iter().any(|part| part.starts_with('[') && part.ends_with(']'));
    if parts.last().is_some_and(|part| part == "route.py") || dynamic {
        let without = without_suffix(path);
        let parts = path_parts(&without);
        let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
        return Some(norm_route(&refs));
    }
    None
}

fn unwrap_statement(node: Node<'_>) -> Node<'_> {
    if node.kind() == "decorated_definition" {
        node.child_by_field_name("definition").unwrap_or(node)
    } else {
        node
    }
}

fn assignment(node: Node<'_>) -> Option<Node<'_>> {
    let statement = unwrap_statement(node);
    if statement.kind() == "assignment" {
        return Some(statement);
    }
    if statement.kind() != "expression_statement" {
        return None;
    }
    named_children(statement)
        .into_iter()
        .find(|child| child.kind() == "assignment")
}

fn assignment_pair<'a>(text: &str, node: Node<'a>) -> Option<(String, Option<Node<'a>>, bool)> {
    let assignment = assignment(node)?;
    let left = assignment.child_by_field_name("left")?;
    if left.kind() != "identifier" {
        return None;
    }
    let right = assignment.child_by_field_name("right");
    let annotated = assignment.child_by_field_name("type").is_some();
    if !annotated && right.is_some_and(|value| value.kind() == "assignment") {
        return None;
    }
    Some((node_text(text, left).to_string(), right, annotated))
}

fn keyword_node_text<'a>(text: &str, call: Node<'a>, name: &str) -> Option<Node<'a>> {
    let arguments = call.child_by_field_name("arguments")?;
    named_children(arguments).into_iter().find(|argument| {
        argument.kind() == "keyword_argument"
            && argument
                .child_by_field_name("name")
                .is_some_and(|key| node_text(text, key) == name)
    })
}

fn keyword_string(text: &str, call: Node<'_>, name: &str) -> String {
    keyword_node_text(text, call, name)
        .and_then(|node| node.child_by_field_name("value").or(Some(node)))
        .and_then(|node| python_string_value(text, node))
        .unwrap_or_default()
}

fn positional_arguments(call: Node<'_>) -> Vec<Node<'_>> {
    call.child_by_field_name("arguments")
        .map(|arguments| {
            named_children(arguments)
                .into_iter()
                .filter(|argument| argument.kind() != "keyword_argument")
                .collect()
        })
        .unwrap_or_default()
}

fn router_value(mut value: Node<'_>, annotated: bool) -> Node<'_> {
    if !annotated {
        while value.kind() == "assignment" {
            let Some(right) = value.child_by_field_name("right") else {
                break;
            };
            value = right;
        }
    }
    value
}

fn router_decl(text: &str, statement: Node<'_>) -> Option<(String, usize, String)> {
    let assignment = assignment(statement)?;
    let left = assignment.child_by_field_name("left")?;
    if left.kind() != "identifier" {
        return None;
    }
    let annotated = assignment.child_by_field_name("type").is_some();
    let right = assignment.child_by_field_name("right")?;
    let value = router_value(right, annotated);
    if value.kind() != "call" {
        return None;
    }
    let function = value.child_by_field_name("function")?;
    if !dotted_name(text, function)?.ends_with("APIRouter") {
        return None;
    }
    Some((
        node_text(text, left).to_string(),
        statement.start_position().row + 1,
        keyword_string(text, value, "prefix"),
    ))
}

fn decorator_call(node: Node<'_>) -> Option<Node<'_>> {
    let mut current = node;
    loop {
        match current.kind() {
            "call" => return Some(current),
            "decorator" | "parenthesized_expression" => {
                current = named_children(current).into_iter().next()?;
            }
            _ => return None,
        }
    }
}

fn decorator_routes(text: &str, decorator: Node<'_>) -> Vec<Route> {
    let Some(parent) = decorator.parent() else {
        return Vec::new();
    };
    if parent.kind() != "decorated_definition"
        || !parent
            .child_by_field_name("definition")
            .is_some_and(|definition| definition.kind() == "function_definition")
    {
        return Vec::new();
    }
    let Some(call) = decorator_call(decorator) else {
        return Vec::new();
    };
    let Some(function) = call.child_by_field_name("function") else {
        return Vec::new();
    };
    if function.kind() != "attribute" {
        return Vec::new();
    }
    let Some(object) = function.child_by_field_name("object") else {
        return Vec::new();
    };
    let Some(receiver) = dotted_name(text, object) else {
        return Vec::new();
    };
    let Some(attribute) = function.child_by_field_name("attribute") else {
        return Vec::new();
    };
    let method = node_text(text, attribute);
    let mut raw = positional_arguments(call)
        .first()
        .and_then(|argument| python_string_value(text, *argument))
        .unwrap_or_default();
    if raw.is_empty() {
        raw = keyword_string(text, call, "path");
    }
    let line = call.start_position().row + 1;
    if HTTP_METHODS.contains(&method) {
        return vec![(receiver, method.to_uppercase(), raw, line)];
    }
    if method != "api_route" {
        return Vec::new();
    }
    let Some(methods) =
        keyword_node_text(text, call, "methods").and_then(|node| node.child_by_field_name("value").or(Some(node)))
    else {
        return Vec::new();
    };
    if !matches!(methods.kind(), "list" | "tuple" | "set") {
        return Vec::new();
    }
    named_children(methods)
        .into_iter()
        .filter_map(|node| python_string_value(text, node))
        .filter(|method| !method.is_empty())
        .map(|method| (receiver.clone(), method.to_uppercase(), raw.clone(), line))
        .collect()
}

fn config_prefix(text: &str, body: Node<'_>) -> String {
    for statement in named_children(body) {
        let Some((name, value, _)) = assignment_pair(text, statement) else {
            continue;
        };
        if name == "env_prefix"
            && let Some(value) = value
            && let Some(prefix) = python_string_value(text, value)
            && !prefix.is_empty()
        {
            return prefix;
        }
    }
    String::new()
}

fn dict_env_prefix(text: &str, dictionary: Node<'_>) -> String {
    for pair in named_children(dictionary) {
        if pair.kind() != "pair" {
            continue;
        }
        let Some(key) = pair.child_by_field_name("key") else {
            continue;
        };
        if python_string_value(text, key).as_deref() != Some("env_prefix") {
            continue;
        }
        return pair
            .child_by_field_name("value")
            .and_then(|value| python_string_value(text, value))
            .unwrap_or_default();
    }
    String::new()
}

fn env_prefix(text: &str, class: Node<'_>) -> String {
    let Some(body) = class.child_by_field_name("body") else {
        return String::new();
    };
    for raw_statement in named_children(body) {
        let statement = unwrap_statement(raw_statement);
        if statement.kind() == "class_definition"
            && statement
                .child_by_field_name("name")
                .is_some_and(|name| node_text(text, name) == "Config")
        {
            let Some(config_body) = statement.child_by_field_name("body") else {
                continue;
            };
            let prefix = config_prefix(text, config_body);
            if !prefix.is_empty() {
                return prefix;
            }
        }
        let Some((name, value, _)) = assignment_pair(text, raw_statement) else {
            continue;
        };
        if name != "model_config" {
            continue;
        }
        let Some(value) = value else {
            continue;
        };
        match value.kind() {
            "call" => return keyword_string(text, value, "env_prefix"),
            "dictionary" => return dict_env_prefix(text, value),
            _ => {}
        }
    }
    String::new()
}

fn annotation_is_class_var(text: &str, annotation: Node<'_>) -> bool {
    let unwrapped = if annotation.kind() == "type" {
        named_children(annotation).into_iter().next().unwrap_or(annotation)
    } else {
        annotation
    };
    let base = if matches!(unwrapped.kind(), "subscript" | "generic_type") {
        unwrapped
            .child_by_field_name("object")
            .or_else(|| unwrapped.child_by_field_name("type"))
            .or_else(|| unwrapped.child_by_field_name("value"))
            .or_else(|| named_children(unwrapped).into_iter().next())
            .unwrap_or(unwrapped)
    } else {
        unwrapped
    };
    dotted_name(text, base).is_some_and(|name| name.rsplit('.').next() == Some("ClassVar"))
        || node_text(text, base).trim_end().ends_with("ClassVar")
}

fn record_settings_class(text: &str, class: Node<'_>, fields: &mut BTreeMap<String, (usize, String)>) {
    let is_settings = class
        .child_by_field_name("superclasses")
        .map(|superclasses| {
            named_children(superclasses)
                .into_iter()
                .any(|base| dotted_name(text, base).is_some_and(|name| name.ends_with("BaseSettings")))
        })
        .unwrap_or(false);
    if !is_settings {
        return;
    }
    let prefix = env_prefix(text, class);
    let Some(body) = class.child_by_field_name("body") else {
        return;
    };
    for statement in named_children(body) {
        let Some(assignment) = assignment(statement) else {
            continue;
        };
        let Some(annotation) = assignment.child_by_field_name("type") else {
            continue;
        };
        let Some(target) = assignment.child_by_field_name("left") else {
            continue;
        };
        if target.kind() != "identifier" {
            continue;
        }
        let name = node_text(text, target);
        if annotation_is_class_var(text, annotation) || name.starts_with('_') || name == "model_config" {
            continue;
        }
        fields
            .entry(format!("{prefix}{name}").to_lowercase())
            .or_insert_with(|| (statement.start_position().row + 1, name.to_string()));
    }
}

fn record_import(text: &str, statement: Node<'_>, imports: &mut BTreeMap<String, (usize, Option<String>)>) {
    let line = statement.start_position().row + 1;
    for name in field_children(statement, "name") {
        let (imported_node, alias) = if name.kind() == "aliased_import" {
            (
                name.child_by_field_name("name").unwrap_or(name),
                name.child_by_field_name("alias"),
            )
        } else {
            (name, None)
        };
        let imported = node_text(text, imported_node);
        if statement.kind() == "import_statement" {
            let local = alias
                .map(|node| node_text(text, node))
                .unwrap_or_else(|| imported.split('.').next().unwrap_or(""));
            imports.insert(local.to_string(), (line, None));
        } else if imported != "*" {
            let local = alias.map(|node| node_text(text, node)).unwrap_or(imported);
            imports.insert(local.to_string(), (line, Some(imported.to_string())));
        }
    }
}

fn include_target(text: &str, call: Node<'_>) -> Option<String> {
    let positional = positional_arguments(call);
    let argument = if let Some(first) = positional.first() {
        *first
    } else {
        let keyword = keyword_node_text(text, call, "router")?;
        keyword.child_by_field_name("value").unwrap_or(keyword)
    };
    dotted_name(text, argument)
}

pub(super) fn analyze_python(text: &str) -> Option<PyFacts> {
    let tree = parse_python_ast(text)?;
    let root = tree.root_node();
    let mut facts = PyFacts::default();
    if text.contains("APIRouter") {
        for statement in named_children(root) {
            if let Some((name, line, prefix)) = router_decl(text, statement) {
                facts.routers.insert(name, (line, prefix));
            }
        }
    }
    let want_imports = text.contains("include_router");
    let mut pending = named_children(root);
    pending.reverse();
    while let Some(node) = pending.pop() {
        match node.kind() {
            "decorator" => facts.routes.extend(decorator_routes(text, node)),
            "class_definition" => record_settings_class(text, node, &mut facts.settings),
            "import_statement" | "import_from_statement" | "future_import_statement" => {
                if want_imports {
                    record_import(text, node, &mut facts.imports);
                }
            }
            "call" if want_imports => {
                let is_include = node
                    .child_by_field_name("function")
                    .and_then(|function| dotted_name(text, function))
                    .is_some_and(|name| name.ends_with("include_router"));
                if is_include {
                    facts.has_include = true;
                    if let Some(target) = include_target(text, node) {
                        facts.mounts.push((target, keyword_string(text, node, "prefix")));
                    }
                }
            }
            _ => {}
        }
        let mut children = named_children(node);
        children.reverse();
        pending.extend(children);
    }
    Some(facts)
}

pub(super) fn collect_python_facts(
    sources: &rustc_hash::FxHashMap<String, SourceFile>,
) -> (BTreeMap<String, PyFacts>, FxHashSet<String>) {
    let mut facts = BTreeMap::new();
    let mut barrels = FxHashSet::default();
    let mut paths: Vec<&String> = sources.keys().collect();
    paths.sort_unstable();
    for path in paths {
        if !path.ends_with(".py") {
            continue;
        }
        let source = &sources[path];
        let (directory, name) = path
            .rfind('/')
            .map_or(("", path.as_str()), |index| (&path[..index], &path[index + 1..]));
        let is_test =
            directory.split('/').any(holds_test_material) || name == "conftest.py" || TEST_FILE_NAME.is_match(name);
        if is_test && name != "__init__.py" {
            continue;
        }
        if name == "__init__.py" && is_pure_barrel(path, source.text()) {
            barrels.insert(path.clone());
        }
        if is_test || !has_py_signal(source.text()) {
            continue;
        }
        if let Some(info) = analyze_python(source.text())
            && (!info.routes.is_empty() || info.has_include || !info.settings.is_empty())
        {
            facts.insert(path.clone(), info);
        }
    }
    (facts, barrels)
}
