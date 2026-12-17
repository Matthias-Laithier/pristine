//! Script (TypeScript/JavaScript) injected-client detection from typed
//! parameters and class fields.

use std::sync::LazyLock;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::clients::injection::matching::{InjectedClient, RECEIVER, called_injections, dotted_path};
use crate::clients::libraries::{SCRIPT_ENTRY_POINTS, script_entry_prefixes};
use crate::clients::literals::string_content;
use crate::clients::script_imports::{binding_targets, import_bindings};
use crate::clients::syntax::{ancestors, named_children, node_text, own_nodes, typed_nodes};
use crate::syntax::{ParsedFile, line_of};

pub const PARAMETER_KINDS: &[&str] = &["required_parameter", "optional_parameter"];
pub const PROPERTY_MODIFIERS: &[&str] = &["accessibility_modifier", "readonly", "override_modifier"];
pub const CLASS_KINDS: &[&str] = &["class_declaration", "abstract_class_declaration", "class"];
pub const TYPE_NAME_KINDS: &[&str] = &["type_identifier", "nested_type_identifier"];
pub const WRAPPER_KINDS: &[&str] = &["type_annotation", "union_type", "parenthesized_type"];
pub const GENERIC_KIND: &str = "generic_type";
pub const FIELD_KIND: &str = "public_field_definition";
pub const THIS: &str = "this";

static CLASS_BOUNDARIES: LazyLock<Vec<&'static str>> = LazyLock::new(|| CLASS_KINDS.to_vec());

pub fn type_bindings(parsed: &ParsedFile) -> FxHashMap<String, String> {
    let mut bindings = FxHashMap::default();
    for statement in typed_nodes(parsed, &["import_statement"]) {
        let Some(module) = string_content(parsed, statement.child_by_field_name("source")) else {
            continue;
        };
        for binding in import_bindings(statement) {
            for (local, target) in binding_targets(parsed, binding, &module, false) {
                bindings.insert(local, target);
            }
        }
    }
    bindings
}

pub fn type_names(parsed: &ParsedFile, annotation: Node<'_>) -> Vec<String> {
    let mut names = Vec::new();
    let mut pending = vec![annotation];
    while let Some(current) = pending.pop() {
        if WRAPPER_KINDS.contains(&current.kind()) {
            let mut children = named_children(current);
            children.reverse();
            pending.extend(children);
        } else if current.kind() == GENERIC_KIND {
            if let Some(name) = current.child_by_field_name("name") {
                pending.push(name);
            }
        } else if TYPE_NAME_KINDS.contains(&current.kind()) {
            names.push(node_text(parsed, current).to_string());
        }
    }
    names
}

pub fn qualified_type(name: &str, bindings: &FxHashMap<String, String>) -> Option<String> {
    let (head, rest) = match name.split_once('.') {
        Some((head, rest)) => (head, rest),
        None => (name, ""),
    };
    let base = bindings.get(head)?;
    if rest.is_empty() {
        Some(base.clone())
    } else {
        Some(format!("{base}/{rest}"))
    }
}

pub fn entry_point(
    parsed: &ParsedFile,
    annotation: Option<Node<'_>>,
    bindings: &FxHashMap<String, String>,
) -> Option<String> {
    let annotation = annotation?;
    let entry_points = &*SCRIPT_ENTRY_POINTS;
    type_names(parsed, annotation)
        .into_iter()
        .filter_map(|name| qualified_type(&name, bindings))
        .find(|name| entry_points.contains(name.as_str()))
}

pub fn owning_class(node: Node<'_>) -> Option<Node<'_>> {
    ancestors(node)
        .into_iter()
        .find(|ancestor| CLASS_KINDS.contains(&ancestor.kind()))
}

pub fn parameter_injections<'t>(parsed: &'t ParsedFile, parameter: Node<'t>, client: &str) -> Vec<InjectedClient<'t>> {
    let name = parameter.child_by_field_name("pattern");
    let function = parameter.parent().and_then(|parent| parent.parent());
    let (Some(name), Some(function)) = (name, function) else {
        return Vec::new();
    };
    if name.kind() != "identifier" {
        return Vec::new();
    }
    let parameter_name = node_text(parsed, name).to_string();
    let line = line_of(parameter);
    let mut found = vec![InjectedClient {
        scope: function,
        path: vec![parameter_name.clone()],
        entry_point: client.to_string(),
        line,
    }];
    let owner = owning_class(function);
    if let Some(owner) = owner {
        let mut cursor = parameter.walk();
        if parameter
            .children(&mut cursor)
            .any(|child| PROPERTY_MODIFIERS.contains(&child.kind()))
        {
            found.push(InjectedClient {
                scope: owner,
                path: vec![RECEIVER.to_string(), parameter_name],
                entry_point: client.to_string(),
                line,
            });
        }
    }
    found
}

pub fn field_injections<'t>(parsed: &'t ParsedFile, field: Node<'t>, client: &str) -> Vec<InjectedClient<'t>> {
    let Some(name) = field.child_by_field_name("name") else {
        return Vec::new();
    };
    let Some(owner) = owning_class(field) else {
        return Vec::new();
    };
    if name.kind() != "property_identifier" {
        return Vec::new();
    }
    vec![InjectedClient {
        scope: owner,
        path: vec![RECEIVER.to_string(), node_text(parsed, name).to_string()],
        entry_point: client.to_string(),
        line: line_of(field),
    }]
}

pub fn script_injections<'t>(parsed: &'t ParsedFile) -> Vec<InjectedClient<'t>> {
    let bindings = type_bindings(parsed);
    let prefixes = script_entry_prefixes();
    if !bindings.values().any(|value| prefixes.contains(value)) {
        return Vec::new();
    }
    let mut kinds: Vec<&str> = PARAMETER_KINDS.to_vec();
    kinds.push(FIELD_KIND);
    let mut found = Vec::new();
    for node in typed_nodes(parsed, &kinds) {
        let Some(client) = entry_point(parsed, node.child_by_field_name("type"), &bindings) else {
            continue;
        };
        if PARAMETER_KINDS.contains(&node.kind()) {
            found.extend(parameter_injections(parsed, node, &client));
        } else {
            found.extend(field_injections(parsed, node, &client));
        }
    }
    found
}

pub fn callee_paths(parsed: &ParsedFile, scope: Node<'_>) -> FxHashSet<Vec<String>> {
    let mut paths = FxHashSet::default();
    for node in own_nodes(parsed, scope, CLASS_BOUNDARIES.as_slice()) {
        if node.kind() != "call_expression" {
            continue;
        }
        let Some(mut path) = dotted_path(parsed, node.child_by_field_name("function")) else {
            continue;
        };
        if path.first().map(String::as_str) == Some(THIS) {
            path[0] = RECEIVER.to_string();
        }
        paths.insert(path);
    }
    paths
}

pub fn script_injected_clients(parsed: &ParsedFile) -> Vec<(String, usize)> {
    let injections = script_injections(parsed);
    called_injections(injections, |scope| callee_paths(parsed, scope))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::Language;

    fn parse(name: &str, text: &str) -> ParsedFile {
        ParsedFile::parse(name.to_string(), Language::TypeScript, text.to_string(), false).expect("parse")
    }

    #[test]
    fn generics_are_unwrapped_and_nested_classes_stop_receiver_ownership() {
        let source = "import type { RedisClientType } from 'redis';\nexport function run(client: RedisClientType<Modules>) {\n  return client.get('k');\n}\nexport class Outer {\n  private client!: RedisClientType<Modules>;\n  makeInner() {\n    return class Inner {\n      run() { return this.client.get('k'); }\n    };\n  }\n}\n";
        let parsed = parse("redis.ts", source);
        assert_eq!(
            script_injected_clients(&parsed),
            vec![("redis/RedisClientType".to_string(), 2)]
        );
    }

    #[test]
    fn class_field_injection_matches_this_calls() {
        let source = "import type { RedisClientType } from 'redis';\nexport class Outer {\n  private client!: RedisClientType<Modules>;\n  run() { return this.client.get('k'); }\n}\n";
        let parsed = parse("redis.ts", source);
        assert_eq!(
            script_injected_clients(&parsed),
            vec![("redis/RedisClientType".to_string(), 3)]
        );
    }

    #[test]
    fn parameter_properties_inject_receiver_paths() {
        let source = "import type { RedisClientType } from 'redis';\nexport class Outer {\n  constructor(private readonly client: RedisClientType<Modules>) {}\n  run() { return this.client.get('k'); }\n}\n";
        let parsed = parse("redis.ts", source);
        let found = script_injected_clients(&parsed);
        assert!(
            found
                .iter()
                .any(|(client, line)| client == "redis/RedisClientType" && *line == 3)
        );
    }

    #[test]
    fn namespace_imports_qualify_nested_types() {
        let source = "import * as redis from 'redis';\nexport function run(client: redis.RedisClientType) {\n  return client.get('k');\n}\n";
        let parsed = parse("redis.ts", source);
        assert_eq!(
            script_injected_clients(&parsed),
            vec![("redis/RedisClientType".to_string(), 2)]
        );
    }

    #[test]
    fn deep_union_annotations_are_iterative() {
        let depth = 1500;
        let union = std::iter::repeat_n("number", depth)
            .chain(std::iter::once("RedisClientType"))
            .collect::<Vec<_>>()
            .join(" | ");
        let source = format!(
            "import type {{ RedisClientType }} from 'redis';\nexport function f(c: {union}) {{ return c.get('k'); }}\n"
        );
        let parsed = parse("deep_client.ts", &source);
        assert_eq!(
            script_injected_clients(&parsed),
            vec![("redis/RedisClientType".to_string(), 2)]
        );
    }

    #[test]
    fn unrelated_types_are_ignored() {
        let parsed = parse("a.ts", "export function run(value: number) { return value; }\n");
        assert!(script_injected_clients(&parsed).is_empty());
    }

    #[test]
    fn type_names_unwrap_union_and_generic_names() {
        let parsed = parse("a.ts", "const value: RedisClientType<Modules> | null = source;\n");
        let annotation = parsed.nodes_of(&["type_annotation"])[0];
        assert_eq!(type_names(&parsed, annotation), vec!["RedisClientType".to_string()]);
    }
}
