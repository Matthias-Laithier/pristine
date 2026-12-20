use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::clients::libraries::SCRIPT_MODEL_CLIENTS;
use crate::clients::literals::string_content;
use crate::clients::script_calls::{LEXICAL_SCOPES, bound_names};
use crate::clients::script_imports::{import_bindings, is_type_only_import};
use crate::syntax::{FUNCTION_KINDS, ParsedFile, named_children, node_text};

use super::{CLASS_DECLARATIONS, DECLARATION_FIELDS, ModelBindings, ScopeTable, TYPE_DECLARATIONS};

fn import_items(statement: Node<'_>) -> Vec<Node<'_>> {
    import_bindings(statement)
        .into_iter()
        .flat_map(|binding| {
            if binding.kind() == "named_imports" {
                named_children(binding)
            } else {
                vec![binding]
            }
        })
        .collect()
}

fn import_name(text: &str, item: Node<'_>) -> String {
    let node = if item.kind() == "namespace_import" {
        item.named_child(0)
    } else {
        item.child_by_field_name("alias")
            .or_else(|| item.child_by_field_name("name"))
    };
    node.map(|node| node_text(text, node))
        .unwrap_or_else(|| node_text(text, item))
        .to_string()
}

fn declaration_names(parsed: &ParsedFile, node: Node<'_>, field: Option<&str>) -> FxHashSet<String> {
    if TYPE_DECLARATIONS.contains(&node.kind()) || CLASS_DECLARATIONS.contains(&node.kind()) {
        return node
            .child_by_field_name("name")
            .map(|name| node_text(&parsed.text, name).to_string())
            .into_iter()
            .collect();
    }
    field
        .map(|field| bound_names(parsed, node.child_by_field_name(field)))
        .unwrap_or_default()
}

fn declaration_scope<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> Node<'a> {
    let function_local = matches!(
        node.kind(),
        "required_parameter" | "optional_parameter" | "type_parameter"
    ) || node
        .parent()
        .is_some_and(|parent| parent.kind() == "variable_declaration")
        || (node.kind() == "for_in_statement"
            && node
                .child_by_field_name("kind")
                .is_some_and(|kind| parsed.node_text(kind) == "var"));
    std::iter::successors(node.parent(), |current| current.parent())
        .find(|ancestor| {
            FUNCTION_KINDS.contains(&ancestor.kind())
                || (function_local && ancestor.kind() == "program")
                || (!function_local && LEXICAL_SCOPES.contains(&ancestor.kind()))
        })
        .unwrap_or(node)
}

fn declaration_owner(parsed: &ParsedFile, node: Node<'_>, field: Option<&str>) -> usize {
    let owns = matches!(node.kind(), "catch_clause" | "function_expression")
        || (node.kind() == "for_in_statement"
            && node
                .child_by_field_name("kind")
                .is_some_and(|kind| node_text(&parsed.text, kind) != "var"));
    if owns || (FUNCTION_KINDS.contains(&node.kind()) && field.is_none()) {
        node.id()
    } else {
        declaration_scope(parsed, node).id()
    }
}

fn bind_table<'a>(table: &mut ScopeTable<'a>, owner: usize, names: FxHashSet<String>, node: Node<'a>) {
    table
        .entry(owner)
        .or_default()
        .extend(names.into_iter().map(|name| (name, node)));
}

impl<'a> ModelBindings<'a> {
    fn register_parameters(&mut self, parsed: &ParsedFile, node: Node<'a>) {
        if !FUNCTION_KINDS.contains(&node.kind()) {
            return;
        }
        let parameters = node
            .child_by_field_name("parameters")
            .map(named_children)
            .unwrap_or_default()
            .into_iter()
            .chain(node.child_by_field_name("parameter"));
        let scope = self.values.entry(node.id()).or_default();
        for parameter in parameters {
            scope.extend(
                bound_names(parsed, Some(parameter))
                    .into_iter()
                    .map(|name| (name, parameter)),
            );
        }
    }

    fn register_import_item(
        &mut self,
        parsed: &ParsedFile,
        owner: usize,
        item: Node<'a>,
        model_sdk: bool,
        type_only: bool,
    ) {
        let name = import_name(&parsed.text, item);
        self.types.entry(owner).or_default().insert(name.clone(), item);
        if model_sdk {
            self.type_imports.insert(item.id());
        }
        if type_only || is_type_only_import(item) {
            return;
        }
        self.values.entry(owner).or_default().insert(name, item);
        if model_sdk {
            self.runtime_imports.insert(item.id());
        }
    }

    pub(super) fn register_import(&mut self, parsed: &ParsedFile, statement: Node<'a>) {
        let owner = declaration_scope(parsed, statement).id();
        let model_sdk = string_content(parsed, statement.child_by_field_name("source"))
            .is_some_and(|source| SCRIPT_MODEL_CLIENTS.contains(&source.as_str()));
        let type_only = is_type_only_import(statement);
        for item in import_items(statement) {
            self.register_import_item(parsed, owner, item, model_sdk, type_only);
        }
    }

    pub(super) fn register_declaration(&mut self, parsed: &ParsedFile, node: Node<'a>) {
        let field = DECLARATION_FIELDS
            .iter()
            .find_map(|(kind, field)| (*kind == node.kind()).then_some(*field));
        self.register_parameters(parsed, node);
        let names = declaration_names(parsed, node, field);
        if names.is_empty() {
            return;
        }
        let owner = declaration_owner(parsed, node, field);
        if TYPE_DECLARATIONS.contains(&node.kind()) {
            bind_table(&mut self.types, owner, names, node);
        } else {
            if CLASS_DECLARATIONS.contains(&node.kind()) {
                bind_table(&mut self.types, owner, names.clone(), node);
            }
            bind_table(&mut self.values, owner, names, node);
        }
    }
}
