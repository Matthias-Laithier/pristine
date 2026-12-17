//! Script binding, scope, and qualified-call helpers.

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::clients::literals::string_content;
use crate::clients::script_imports::{binding_targets, import_bindings, is_type_only_import};
use crate::clients::syntax::{ancestors, named_children, node_text, typed_nodes};
use crate::syntax::{FUNCTION_KINDS, ParsedFile};

pub const LEXICAL_SCOPES: &[&str] = &[
    "program",
    "statement_block",
    "catch_clause",
    "for_statement",
    "for_in_statement",
    "switch_body",
];

pub const BINDING_FIELDS: &[(&str, &str)] = &[
    ("pair_pattern", "value"),
    ("assignment_pattern", "left"),
    ("required_parameter", "pattern"),
    ("optional_parameter", "pattern"),
    ("object_assignment_pattern", "left"),
];

pub const DECLARATION_FIELDS: &[(&str, &str)] = &[
    ("variable_declarator", "name"),
    ("assignment_expression", "left"),
    ("function_declaration", "name"),
    ("class_declaration", "name"),
    ("abstract_class_declaration", "name"),
];

pub const SCOPE_PARAM_FIELDS: &[(&str, &str)] = &[("catch_clause", "parameter"), ("for_in_statement", "left")];

pub const LOCAL_BOUNDARIES: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "class_declaration",
    "abstract_class_declaration",
    "class",
];

pub const VAR_SCOPES: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "program",
];

pub const PATTERN_CONTAINERS: &[&str] = &["object_pattern", "array_pattern", "rest_pattern", "formal_parameters"];

pub const BOUND_IDENTIFIERS: &[&str] = &["identifier", "shorthand_property_identifier_pattern", "type_identifier"];

pub fn script_bindings(parsed: &ParsedFile) -> FxHashMap<String, String> {
    let mut targets: FxHashMap<String, String> = FxHashMap::default();
    for statement in typed_nodes(parsed, &["import_statement"]) {
        let Some(source) = string_content(parsed, statement.child_by_field_name("source")) else {
            continue;
        };
        if is_type_only_import(statement) {
            continue;
        }
        for binding in import_bindings(statement) {
            for (local, target) in binding_targets(parsed, binding, &source, true) {
                targets.insert(local, target);
            }
        }
    }
    targets
}

pub fn enclosing_function(node: Node<'_>) -> Option<Node<'_>> {
    let mut current = node.parent();
    while let Some(ancestor) = current {
        if crate::syntax::FUNCTION_KINDS.contains(&ancestor.kind()) {
            return Some(ancestor);
        }
        current = ancestor.parent();
    }
    None
}

pub fn bound_names(parsed: &ParsedFile, pattern: Option<Node<'_>>) -> FxHashSet<String> {
    let mut names = FxHashSet::default();
    let Some(pattern) = pattern else {
        return names;
    };
    let mut pending = vec![pattern];
    while let Some(current) = pending.pop() {
        if BOUND_IDENTIFIERS.contains(&current.kind()) {
            names.insert(node_text(parsed, current).to_string());
            continue;
        }
        if let Some((_, field)) = BINDING_FIELDS.iter().find(|(kind, _)| *kind == current.kind()) {
            if let Some(child) = current.child_by_field_name(field) {
                pending.push(child);
                continue;
            }
        }
        if PATTERN_CONTAINERS.contains(&current.kind()) && current.named_child_count() > 0 {
            let mut children = named_children(current);
            children.reverse();
            pending.extend(children);
        }
    }
    names
}

pub fn local_nodes<'t>(parsed: &ParsedFile, scope: Node<'t>, include_blocks: bool) -> Vec<Node<'t>> {
    let _ = parsed;
    if scope.named_child_count() == 0 {
        return Vec::new();
    }
    let mut pending = named_children(scope);
    let mut nodes = Vec::new();
    while let Some(node) = pending.pop() {
        nodes.push(node);
        let boundary =
            LOCAL_BOUNDARIES.contains(&node.kind()) || (!include_blocks && LEXICAL_SCOPES.contains(&node.kind()));
        if !boundary && node.named_child_count() > 0 {
            pending.extend(named_children(node));
        }
    }
    nodes
}

pub fn imported_names(parsed: &ParsedFile, statement: Node<'_>) -> FxHashSet<String> {
    if is_type_only_import(statement) {
        return FxHashSet::default();
    }
    let mut names = FxHashSet::default();
    for binding in import_bindings(statement) {
        for (name, _) in binding_targets(parsed, binding, "", true) {
            names.insert(name);
        }
    }
    names
}

pub fn declaration_names(parsed: &ParsedFile, node: Node<'_>, include_imports: bool) -> FxHashSet<String> {
    if node.kind() == "import_statement" {
        return if include_imports {
            imported_names(parsed, node)
        } else {
            FxHashSet::default()
        };
    }
    let field = DECLARATION_FIELDS
        .iter()
        .find(|(kind, _)| *kind == node.kind())
        .map(|(_, field)| *field)
        .unwrap_or("");
    bound_names(parsed, node.child_by_field_name(field))
}

pub fn function_var_names(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    if node.kind() == "for_in_statement"
        && node
            .child_by_field_name("kind")
            .is_some_and(|kind| node_text(parsed, kind) == "var")
    {
        return bound_names(parsed, node.child_by_field_name("left"));
    }
    if node.kind() == "variable_declarator"
        && node
            .parent()
            .is_some_and(|parent| parent.kind() == "variable_declaration")
    {
        return bound_names(parsed, node.child_by_field_name("name"));
    }
    FxHashSet::default()
}

fn child_entries(node: Node<'_>, enters_block: bool) -> Vec<(Node<'_>, bool)> {
    named_children(node)
        .into_iter()
        .map(|child| (child, enters_block))
        .collect()
}

fn collect_scope_names(
    parsed: &ParsedFile,
    scope: Node<'_>,
    include_imports: bool,
    hoist_vars: bool,
    names: &mut FxHashSet<String>,
) {
    if scope.named_child_count() == 0 {
        return;
    }
    let mut pending: Vec<(Node<'_>, bool)> = child_entries(scope, false);
    while let Some((node, in_block)) = pending.pop() {
        if !in_block {
            names.extend(declaration_names(parsed, node, include_imports));
        }
        if hoist_vars {
            names.extend(function_var_names(parsed, node));
        }
        let enters_block = in_block || LEXICAL_SCOPES.contains(&node.kind());
        if !LOCAL_BOUNDARIES.contains(&node.kind()) && (!enters_block || hoist_vars) && node.named_child_count() > 0 {
            pending.extend(child_entries(node, enters_block));
        }
    }
}

pub fn scope_names(parsed: &ParsedFile, scope: Node<'_>, include_imports: bool) -> FxHashSet<String> {
    let parameter = if FUNCTION_KINDS.contains(&scope.kind()) {
        scope
            .child_by_field_name("parameters")
            .or_else(|| scope.child_by_field_name("parameter"))
    } else {
        let field = SCOPE_PARAM_FIELDS
            .iter()
            .find(|(kind, _)| *kind == scope.kind())
            .map(|(_, field)| *field)
            .unwrap_or("");
        scope.child_by_field_name(field)
    };
    let mut names = bound_names(parsed, parameter);
    collect_scope_names(
        parsed,
        scope,
        include_imports,
        VAR_SCOPES.contains(&scope.kind()),
        &mut names,
    );
    names
}

pub struct ScriptScopes {
    names: FxHashMap<(usize, bool), FxHashSet<String>>,
}

impl Default for ScriptScopes {
    fn default() -> Self {
        Self::new()
    }
}

impl ScriptScopes {
    pub fn new() -> Self {
        Self {
            names: FxHashMap::default(),
        }
    }

    pub fn declared(&mut self, parsed: &ParsedFile, scope: Node<'_>, include_imports: bool) -> FxHashSet<String> {
        let key = (scope.id(), include_imports);
        if let Some(cached) = self.names.get(&key) {
            return cached.clone();
        }
        let names = scope_names(parsed, scope, include_imports);
        self.names.insert(key, names.clone());
        names
    }

    pub fn is_shadowed(&mut self, parsed: &ParsedFile, node: Node<'_>, name: &str, include_imports: bool) -> bool {
        for scope in ancestors(node) {
            if (FUNCTION_KINDS.contains(&scope.kind()) || LEXICAL_SCOPES.contains(&scope.kind()))
                && self.declared(parsed, scope, include_imports).contains(name)
            {
                return true;
            }
        }
        false
    }
}

pub fn qualified_script_call(
    parsed: &ParsedFile,
    call: Node<'_>,
    bindings: &FxHashMap<String, String>,
    scopes: &mut ScriptScopes,
) -> Option<String> {
    let callee = call
        .child_by_field_name("function")
        .map(|function| node_text(parsed, function))
        .unwrap_or("");
    let (head, tail) = match callee.split_once('.') {
        Some((head, tail)) => (head, tail),
        None => (callee, ""),
    };
    let target = bindings.get(head)?;
    if scopes.is_shadowed(parsed, call, head, false) {
        return None;
    }
    if tail.is_empty() {
        Some(target.clone())
    } else {
        Some(format!("{target}/{}", tail.replace('.', "/")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::Language;

    fn parse(name: &str, text: &str) -> ParsedFile {
        ParsedFile::parse(name.to_string(), Language::TypeScript, text.to_string(), false).expect("parse")
    }

    #[test]
    fn script_bindings_skip_type_only_imports() {
        let parsed = parse("a.ts", "import fs from 'node:fs';\nimport type { T } from 'types';\n");
        let bindings = script_bindings(&parsed);
        assert_eq!(bindings.get("fs").map(String::as_str), Some("node:fs/default"));
        assert!(!bindings.contains_key("T"));
    }

    #[test]
    fn qualified_calls_resolve_and_respect_shadowing() {
        let parsed = parse(
            "a.ts",
            "import fs from 'node:fs';\nexport function demo() {\n  class fs {\n    static readFileSync(p: string) { return p; }\n  }\n  return fs.readFileSync('x');\n}\n",
        );
        let bindings = script_bindings(&parsed);
        let call = parsed.nodes_of(&["call_expression"])[0];
        let mut scopes = ScriptScopes::new();
        assert_eq!(qualified_script_call(&parsed, call, &bindings, &mut scopes), None);
    }

    #[test]
    fn qualified_calls_without_shadowing() {
        let parsed = parse("a.ts", "import fs from 'node:fs';\nfs.readFileSync('x');\n");
        let bindings = script_bindings(&parsed);
        let call = parsed.nodes_of(&["call_expression"])[0];
        let mut scopes = ScriptScopes::new();
        assert_eq!(
            qualified_script_call(&parsed, call, &bindings, &mut scopes).as_deref(),
            Some("node:fs/default/readFileSync")
        );
    }

    #[test]
    fn bound_names_handle_deep_patterns() {
        let depth = 200;
        let pattern = format!("{}x{}", "[".repeat(depth), "]".repeat(depth));
        let parsed = parse("a.ts", &format!("const {pattern} = source;\n"));
        let declarator = parsed.nodes_of(&["variable_declarator"])[0];
        assert_eq!(
            bound_names(&parsed, declarator.child_by_field_name("name")),
            ["x".to_string()].into_iter().collect()
        );
    }

    #[test]
    fn local_nodes_stop_at_functions_and_blocks() {
        let parsed = parse(
            "a.ts",
            "function outer() {\n  const a = 1;\n  function inner() { const b = 2; }\n}\n",
        );
        let outer = parsed.nodes_of(&["function_declaration"])[0];
        let nodes = local_nodes(&parsed, outer, false);
        assert!(nodes.iter().any(|node| node.kind() == "statement_block"));
        assert!(!nodes.iter().any(|node| node.kind() == "variable_declarator"));
        let with_blocks = local_nodes(&parsed, outer, true);
        assert!(with_blocks.iter().any(|node| node.kind() == "variable_declarator"));
        // The inner function node itself is visible, but its body is not walked.
        let inner = parsed.nodes_of(&["function_declaration"])[1];
        assert!(with_blocks.iter().any(|node| node.id() == inner.id()));
        assert_eq!(
            with_blocks
                .iter()
                .filter(|node| node.kind() == "variable_declarator")
                .count(),
            1
        );
    }

    #[test]
    fn imported_and_declaration_names() {
        let parsed = parse("a.ts", "import { Alpha, Beta as B } from 'pkg';\nconst value = 1;\n");
        let statement = parsed.nodes_of(&["import_statement"])[0];
        let names = imported_names(&parsed, statement);
        assert!(names.contains("Alpha"));
        assert!(names.contains("B"));
        let declarator = parsed.nodes_of(&["variable_declarator"])[0];
        assert!(declaration_names(&parsed, declarator, true).contains("value"));
    }
}
