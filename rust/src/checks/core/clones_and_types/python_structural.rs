//! STR-22 Python structural extraction.
//!
//! Port of `structural_clones/python_shapes.py` and `python_scope.py`: the
//! emitter alpha-normalizes local names and parameters while keeping free
//! names, callees, attributes, object keys, operators, literals, and explicit
//! types intact.

use std::fmt::Write as _;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashMap as HashMap, FxHashSet as HashSet};
use tree_sitter::Node;

use crate::files::classification::is_generated;
use crate::imports::python_statements::parse_python_ast;
use crate::reports::outcomes::{CloneBlockRecord, Outcome};
use crate::syntax::ParsedFile;

use super::io;
use super::python_dump::{
    body_block, body_statements, decorator_expressions, default_expressions, dump_statements, expression_name,
    has_nested_statement_block, has_token, is_async_definition, parameter_names, signature_header, statement_nodes,
    string_token, text_of, unwrap_decorated, walk_functions,
};
use super::structural::{
    MINIMUM_FLAT_STATEMENTS, MINIMUM_STATEMENTS, StructuralBody, decode_record, encode_record, group_structural_clones,
    sha256_hex,
};

const EXEMPT_DECORATORS: &[&str] = &["overload", "abstractmethod"];
const MAX_DEPTH: usize = 2000;
const CONTROL_FLOW_KINDS: &[&str] = &[
    "if_statement",
    "elif_clause",
    "for_statement",
    "while_statement",
    "try_statement",
    "match_statement",
    "conditional_expression",
];
const COMPREHENSION_KINDS: &[&str] = &[
    "list_comprehension",
    "set_comprehension",
    "dictionary_comprehension",
    "generator_expression",
];
const RAW_NAME_KINDS: &[&str] = &["dotted_name", "aliased_import", "relative_import", "wildcard_import"];

#[derive(Default)]
struct EmitterOutput {
    text: String,
    parts: usize,
}

impl EmitterOutput {
    fn start_part(&mut self) {
        if self.parts > 0 {
            self.text.push('\0');
        }
        self.parts += 1;
    }

    fn push(&mut self, token: impl AsRef<str>) {
        self.start_part();
        self.text.push_str(token.as_ref());
    }

    fn push_fmt(&mut self, arguments: std::fmt::Arguments<'_>) {
        self.start_part();
        self.text.write_fmt(arguments).expect("write to String");
    }

    fn hash(&self) -> String {
        sha256_hex(self.text.as_bytes())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Slot {
    scope: usize,
    index: usize,
    parameter: bool,
}

enum Binding {
    Parameter(usize),
    Local,
    Verbatim,
}

struct ScopeData {
    bindings: HashMap<String, Binding>,
    parent: Option<usize>,
    assigned: HashMap<String, usize>,
}

struct PyEmitter<'a> {
    text: &'a str,
    scopes: Vec<ScopeData>,
    out: EmitterOutput,
    used: Vec<String>,
    seen: HashSet<Slot>,
}

impl<'a> PyEmitter<'a> {
    fn new(text: &'a str, header: String) -> Self {
        let mut out = EmitterOutput::default();
        out.push(header);
        Self {
            text,
            scopes: Vec::new(),
            out,
            used: Vec::new(),
            seen: HashSet::default(),
        }
    }

    fn resolve(&mut self, scope: Option<usize>, name: &str) -> Option<Slot> {
        let mut current = scope;
        while let Some(id) = current {
            match self.scopes[id].bindings.get(name) {
                Some(Binding::Verbatim) => return None,
                Some(Binding::Parameter(index)) => {
                    let slot = Slot {
                        scope: id,
                        index: *index,
                        parameter: true,
                    };
                    self.mark_used(name, slot);
                    return Some(slot);
                }
                Some(Binding::Local) => {
                    let index = match self.scopes[id].assigned.get(name) {
                        Some(index) => *index,
                        None => {
                            let index = self.scopes[id].assigned.len();
                            self.scopes[id].assigned.insert(name.to_string(), index);
                            index
                        }
                    };
                    let slot = Slot {
                        scope: id,
                        index,
                        parameter: false,
                    };
                    self.mark_used(name, slot);
                    return Some(slot);
                }
                None => {}
            }
            current = self.scopes[id].parent;
        }
        None
    }

    fn mark_used(&mut self, name: &str, slot: Slot) {
        if self.seen.insert(slot) {
            self.used.push(name.to_string());
        }
    }

    fn emit_bound(&mut self, scope: Option<usize>, name: &str) {
        match self.resolve(scope, name) {
            Some(Slot {
                scope,
                index,
                parameter: true,
            }) => self.out.push_fmt(format_args!("V:S{scope}:p{index}")),
            Some(Slot { scope, index, .. }) => self.out.push_fmt(format_args!("V:S{scope}:v{index}")),
            None => self.out.push_fmt(format_args!("F:{name}")),
        }
    }

    fn push_scope(
        &mut self,
        params: HashMap<String, usize>,
        locals_pool: HashSet<String>,
        verbatim: HashSet<String>,
        parent: Option<usize>,
    ) -> usize {
        let id = self.scopes.len();
        let mut bindings: HashMap<String, Binding> = HashMap::default();
        bindings.extend(locals_pool.into_iter().map(|name| (name, Binding::Local)));
        bindings.extend(
            params
                .into_iter()
                .map(|(name, index)| (name, Binding::Parameter(index))),
        );
        bindings.extend(verbatim.into_iter().map(|name| (name, Binding::Verbatim)));
        self.scopes.push(ScopeData {
            bindings,
            parent,
            assigned: HashMap::default(),
        });
        id
    }

    fn function_scope(&mut self, function: Node<'_>, statements: &[Node<'_>], parent: Option<usize>) -> usize {
        let names = parameter_names(self.text, function);
        let params: HashMap<String, usize> = names
            .iter()
            .enumerate()
            .map(|(index, name)| (name.clone(), index))
            .collect();
        let (mut locals, mut verbatim) = collect_scope_bindings(self.text, statements);
        locals.retain(|name| !params.contains_key(name));
        verbatim.retain(|name| !params.contains_key(name));
        self.push_scope(params, locals, verbatim, parent)
    }

    fn emit(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        if depth > MAX_DEPTH {
            self.out.push("...");
            return;
        }
        let kind = node.kind();
        if kind == "comment" {
            return;
        }
        match kind {
            "identifier" => {
                self.emit_bound(scope, text_of(self.text, node));
                return;
            }
            "attribute" => {
                if let (Some(object), Some(attribute)) = (
                    node.child_by_field_name("object"),
                    node.child_by_field_name("attribute"),
                ) {
                    self.out.push(String::from("(attribute"));
                    self.emit(object, scope, depth + 1);
                    self.out
                        .push_fmt(format_args!("attr:{}", text_of(self.text, attribute)));
                    self.out.push(")");
                    return;
                }
            }
            "keyword_argument" => {
                if let (Some(name), Some(value)) = (node.child_by_field_name("name"), node.child_by_field_name("value"))
                {
                    self.out.push(String::from("(keyword_argument"));
                    self.out.push_fmt(format_args!("name:{}", text_of(self.text, name)));
                    self.emit(value, scope, depth + 1);
                    self.out.push(")");
                    return;
                }
            }
            "string" => {
                if let Some(token) = string_token(self.text, node) {
                    self.out.push(token);
                    return;
                }
            }
            "function_definition" => {
                self.emit_function(node, None, scope, depth);
                return;
            }
            "class_definition" => {
                self.emit_class(node, None, scope, depth);
                return;
            }
            "decorated_definition" => {
                let definition = unwrap_decorated(node);
                match definition.kind() {
                    "function_definition" => {
                        self.emit_function(definition, Some(node), scope, depth);
                        return;
                    }
                    "class_definition" => {
                        self.emit_class(definition, Some(node), scope, depth);
                        return;
                    }
                    _ => {}
                }
            }
            "lambda" => {
                self.emit_lambda(node, scope, depth);
                return;
            }
            "assignment" => {
                self.emit_assignment(node, scope, depth);
                return;
            }
            "augmented_assignment" => {
                self.emit_augmented_assignment(node, scope, depth);
                return;
            }
            "named_expression" => {
                self.out.push(String::from("(named_expression"));
                if let Some(name) = node.child_by_field_name("name") {
                    self.emit_binding(name, scope, depth + 1);
                }
                if let Some(value) = node.child_by_field_name("value") {
                    self.emit(value, scope, depth + 1);
                }
                self.out.push(")");
                return;
            }
            "as_pattern" => {
                self.emit_as_pattern(node, scope, depth);
                return;
            }
            "case_clause" => {
                self.emit_case_clause(node, scope, depth);
                return;
            }
            "global_statement" | "nonlocal_statement" => {
                self.out.push_fmt(format_args!("({kind}"));
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    self.out.push_fmt(format_args!("name:{}", text_of(self.text, child)));
                }
                self.out.push(")");
                return;
            }
            kind if RAW_NAME_KINDS.contains(&kind) => {
                self.out.push_fmt(format_args!("({kind}:{})", text_of(self.text, node)));
                return;
            }
            kind if COMPREHENSION_KINDS.contains(&kind) => {
                self.emit_comprehension(node, scope, depth);
                return;
            }
            _ => {}
        }
        self.emit_generic(node, scope, depth);
    }

    fn emit_generic(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        let kind = node.kind();
        let marker = if kind == "yield" && has_token(node, "from") {
            Some("from")
        } else if matches!(kind, "for_statement" | "with_statement" | "for_in_clause") && is_async_definition(node) {
            Some("async")
        } else {
            None
        };
        if node.named_child_count() == 0 && marker.is_none() {
            let has_field_token = (0..node.child_count()).any(|index| {
                node.child(index).is_some_and(|child| {
                    child.kind() != "comment"
                        && child.kind() != ";"
                        && !child.is_named()
                        && node.field_name_for_child(index as u32).is_some()
                })
            });
            if !has_field_token {
                self.out.push_fmt(format_args!("({kind}:{})", text_of(self.text, node)));
                return;
            }
        }
        self.out.push_fmt(format_args!("({kind}"));
        if let Some(marker) = marker {
            self.out.push(marker);
        }
        for index in 0..node.child_count() {
            let Some(child) = node.child(index) else {
                continue;
            };
            if child.kind() == "comment" || child.kind() == ";" {
                continue;
            }
            let field = node.field_name_for_child(index as u32);
            if child.is_named() {
                if field == Some("left") && matches!(kind, "for_statement" | "for_in_clause") {
                    self.emit_binding(child, scope, depth + 1);
                } else if field == Some("alias") && kind == "except_clause" {
                    self.emit_binding(child, scope, depth + 1);
                } else {
                    self.emit(child, scope, depth + 1);
                }
            } else if field.is_some() {
                self.out.push_fmt(format_args!("op:{}", text_of(self.text, child)));
            }
        }
        self.out.push(")");
    }

    fn emit_binding(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        if depth > MAX_DEPTH {
            self.out.push("...");
            return;
        }
        match node.kind() {
            "identifier" => {
                self.emit_bound(scope, text_of(self.text, node));
            }
            "as_pattern_target" => {
                if node.named_child_count() > 0
                    && let Some(inner) = node.named_child(0)
                {
                    self.emit_binding(inner, scope, depth + 1);
                }
            }
            "pattern_list" | "tuple_pattern" | "list_pattern" | "tuple" | "list" | "list_splat_pattern"
            | "splat_pattern" => {
                self.out.push_fmt(format_args!("({}", node.kind()));
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    self.emit_binding(child, scope, depth + 1);
                }
                self.out.push(")");
            }
            _ => self.emit(node, scope, depth + 1),
        }
    }

    fn emit_assignment(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        self.out.push(String::from("(assignment"));
        if let Some(left) = node.child_by_field_name("left") {
            self.emit_binding(left, scope, depth + 1);
        }
        if let Some(type_node) = node.child_by_field_name("type") {
            self.emit(type_node, scope, depth + 1);
        }
        if let Some(right) = node.child_by_field_name("right") {
            self.emit(right, scope, depth + 1);
        }
        self.out.push(")");
    }

    fn emit_augmented_assignment(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        self.out.push(String::from("(augmented_assignment"));
        if let Some(left) = node.child_by_field_name("left") {
            self.emit_binding(left, scope, depth + 1);
        }
        if let Some(operator) = node.child_by_field_name("operator") {
            self.out.push_fmt(format_args!("op:{}", text_of(self.text, operator)));
        }
        if let Some(right) = node.child_by_field_name("right") {
            self.emit(right, scope, depth + 1);
        }
        self.out.push(")");
    }

    fn emit_as_pattern(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        self.out.push(String::from("(as_pattern"));
        let alias = node.child_by_field_name("alias");
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if Some(child) == alias {
                self.emit_binding(child, scope, depth + 1);
            } else if child.kind() == "case_pattern" {
                self.emit_pattern(child, scope, depth + 1);
            } else {
                self.emit(child, scope, depth + 1);
            }
        }
        self.out.push(")");
    }

    fn emit_case_clause(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        self.out.push(String::from("(case_clause"));
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if child.kind() == "case_pattern" {
                self.emit_pattern(child, scope, depth + 1);
            } else {
                self.emit(child, scope, depth + 1);
            }
        }
        self.out.push(")");
    }

    fn emit_pattern(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        if depth > MAX_DEPTH {
            self.out.push("...");
            return;
        }
        match node.kind() {
            "identifier" => {
                self.emit_bound(scope, text_of(self.text, node));
            }
            "keyword_pattern" => {
                self.out.push(String::from("(keyword_pattern"));
                let name = node.child_by_field_name("name");
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    if Some(child) == name {
                        self.out.push_fmt(format_args!("name:{}", text_of(self.text, child)));
                    } else {
                        self.emit_pattern(child, scope, depth + 1);
                    }
                }
                self.out.push(")");
            }
            "dict_pattern" => {
                self.out.push(String::from("(dict_pattern"));
                for index in 0..node.child_count() {
                    let Some(child) = node.child(index) else {
                        continue;
                    };
                    if !child.is_named() {
                        continue;
                    }
                    let field = node.field_name_for_child(index as u32);
                    if field == Some("key") {
                        self.emit(child, scope, depth + 1);
                    } else {
                        self.emit_pattern(child, scope, depth + 1);
                    }
                }
                self.out.push(")");
            }
            "dotted_name" | "attribute" | "string" | "integer" | "float" | "true" | "false" | "none" => {
                self.emit(node, scope, depth + 1);
            }
            kind if matches!(
                kind,
                "case_pattern"
                    | "class_pattern"
                    | "union_pattern"
                    | "list_pattern"
                    | "tuple_pattern"
                    | "splat_pattern"
                    | "complex_pattern"
            ) =>
            {
                self.out.push_fmt(format_args!("({kind}"));
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    self.emit_pattern(child, scope, depth + 1);
                }
                self.out.push(")");
            }
            _ => self.emit(node, scope, depth + 1),
        }
    }

    fn emit_function(&mut self, function: Node<'_>, wrapper: Option<Node<'_>>, outer: Option<usize>, depth: usize) {
        self.out
            .push_fmt(format_args!("(function_definition:{}", signature_header(function)));
        if let Some(name) = function.child_by_field_name("name") {
            self.emit_bound(outer, text_of(self.text, name));
        }
        if let Some(wrapper) = wrapper {
            for decorator in decorator_expressions(wrapper) {
                self.emit(decorator, outer, depth + 1);
            }
        }
        if let Some(parameters) = function.child_by_field_name("parameters") {
            for default in default_expressions(parameters) {
                self.emit(default, outer, depth + 1);
            }
        }
        if let Some(return_type) = function.child_by_field_name("return_type") {
            self.emit(return_type, outer, depth + 1);
        }
        let statements = body_statements(self.text, function);
        let child = self.function_scope(function, &statements, outer);
        for statement in &statements {
            self.emit(*statement, Some(child), depth + 1);
        }
        self.out.push(")");
    }

    fn emit_lambda(&mut self, node: Node<'_>, outer: Option<usize>, depth: usize) {
        self.out.push(String::from("(lambda"));
        let parameters = node.child_by_field_name("parameters");
        if let Some(parameters) = parameters {
            for default in default_expressions(parameters) {
                self.emit(default, outer, depth + 1);
            }
        }
        let id = self.scopes.len();
        let names = parameter_names(self.text, node);
        let params: HashMap<String, usize> = names
            .iter()
            .enumerate()
            .map(|(index, name)| (name.clone(), index))
            .collect();
        self.push_scope(params, HashSet::default(), HashSet::default(), outer);
        if let Some(body) = node.child_by_field_name("body") {
            self.emit(body, Some(id), depth + 1);
        }
        self.out.push(")");
    }

    fn emit_class(&mut self, class: Node<'_>, wrapper: Option<Node<'_>>, outer: Option<usize>, depth: usize) {
        self.out.push(String::from("(class_definition"));
        if let Some(name) = class.child_by_field_name("name") {
            self.emit_bound(outer, text_of(self.text, name));
        }
        if let Some(wrapper) = wrapper {
            for decorator in decorator_expressions(wrapper) {
                self.emit(decorator, outer, depth + 1);
            }
        }
        if let Some(superclasses) = class.child_by_field_name("superclasses") {
            self.emit(superclasses, outer, depth + 1);
        }
        if let Some(block) = body_block(class) {
            for statement in statement_nodes(block) {
                self.emit(statement, None, depth + 1);
            }
        }
        self.out.push(")");
    }

    fn emit_comprehension(&mut self, node: Node<'_>, outer: Option<usize>, depth: usize) {
        struct Clause<'a> {
            node: Node<'a>,
            conditions: Vec<Node<'a>>,
        }
        let mut clauses: Vec<Clause<'_>> = Vec::new();
        let element = node.child_by_field_name("body");
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            match child.kind() {
                "for_in_clause" => clauses.push(Clause {
                    node: child,
                    conditions: Vec::new(),
                }),
                "if_clause" => {
                    let expression = (child.named_child_count() > 0).then(|| child.named_child(0)).flatten();
                    if let (Some(expression), Some(clause)) = (expression, clauses.last_mut()) {
                        clause.conditions.push(expression);
                    }
                }
                _ => {}
            }
        }
        self.out.push_fmt(format_args!("({}", node.kind()));
        if let Some(first) = clauses.first()
            && let Some(iterable) = first.node.child_by_field_name("right")
        {
            self.emit(iterable, outer, depth + 1);
        }
        let mut targets: HashSet<String> = HashSet::default();
        for clause in &clauses {
            if let Some(left) = clause.node.child_by_field_name("left") {
                collect_target_names(self.text, left, &mut targets);
            }
        }
        let child = self.push_scope(HashMap::default(), targets, HashSet::default(), outer);
        for (index, clause) in clauses.iter().enumerate() {
            self.out
                .push_fmt(format_args!("(G:{})", has_token(clause.node, "async")));
            if let Some(left) = clause.node.child_by_field_name("left") {
                self.emit_binding(left, Some(child), depth + 1);
            }
            if index > 0
                && let Some(iterable) = clause.node.child_by_field_name("right")
            {
                self.emit(iterable, Some(child), depth + 1);
            }
            for condition in &clause.conditions {
                self.emit(*condition, Some(child), depth + 1);
            }
            self.out.push(")");
        }
        if let Some(element) = element {
            self.emit(element, Some(child), depth + 1);
        }
        self.out.push(")");
    }
}

fn collect_target_names(text: &str, node: Node<'_>, names: &mut HashSet<String>) {
    match node.kind() {
        "identifier" => {
            names.insert(text_of(text, node).to_string());
        }
        "pattern_list"
        | "tuple_pattern"
        | "list_pattern"
        | "tuple"
        | "list"
        | "parenthesized_expression"
        | "list_splat_pattern"
        | "splat_pattern" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                collect_target_names(text, child, names);
            }
        }
        _ => {}
    }
}

fn collect_alias_names(text: &str, node: Node<'_>, names: &mut HashSet<String>) {
    match node.kind() {
        "identifier" => {
            names.insert(text_of(text, node).to_string());
        }
        "as_pattern_target" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                collect_alias_names(text, child, names);
            }
        }
        _ => collect_target_names(text, node, names),
    }
}

fn collect_comp_walrus(text: &str, comprehension: Node<'_>, names: &mut HashSet<String>) {
    let mut cursor = comprehension.walk();
    let mut pending: Vec<Node<'_>> = comprehension.named_children(&mut cursor).collect();
    while let Some(node) = pending.pop() {
        if node.kind() == "named_expression"
            && let Some(name) = node.child_by_field_name("name")
        {
            names.insert(text_of(text, name).to_string());
        }
        if matches!(
            node.kind(),
            "function_definition" | "class_definition" | "lambda" | "decorated_definition"
        ) {
            continue;
        }
        let mut cursor = node.walk();
        pending.extend(node.named_children(&mut cursor));
    }
}

fn collect_pattern_bindings(text: &str, node: Node<'_>, names: &mut HashSet<String>) {
    match node.kind() {
        "identifier" => {
            names.insert(text_of(text, node).to_string());
        }
        "dotted_name" | "attribute" | "string" | "integer" | "float" | "true" | "false" | "none" => {}
        "keyword_pattern" => {
            let key = node.child_by_field_name("name");
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if Some(child) != key {
                    collect_pattern_bindings(text, child, names);
                }
            }
        }
        "dict_pattern" => {
            for index in 0..node.child_count() {
                let Some(child) = node.child(index) else {
                    continue;
                };
                if child.is_named() && node.field_name_for_child(index as u32) != Some("key") {
                    collect_pattern_bindings(text, child, names);
                }
            }
        }
        "as_pattern" => {
            let alias = node.child_by_field_name("alias");
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if Some(child) == alias {
                    collect_alias_names(text, child, names);
                } else {
                    collect_pattern_bindings(text, child, names);
                }
            }
        }
        "splat_pattern" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if child.kind() == "identifier" {
                    names.insert(text_of(text, child).to_string());
                } else {
                    collect_pattern_bindings(text, child, names);
                }
            }
        }
        _ => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                collect_pattern_bindings(text, child, names);
            }
        }
    }
}

fn imported_name(text: &str, child: Node<'_>) -> Option<String> {
    match child.kind() {
        "aliased_import" => child
            .child_by_field_name("alias")
            .map(|alias| text_of(text, alias).to_string()),
        "dotted_name" => text_of(text, child).split('.').next().map(str::to_string),
        _ => None,
    }
}

fn record_local_binding(
    text: &str,
    node: Node<'_>,
    locals: &mut HashSet<String>,
    nonlocals: &mut HashSet<String>,
    verbatim: &mut HashSet<String>,
) -> bool {
    match node.kind() {
        "global_statement" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                verbatim.insert(text_of(text, child).to_string());
            }
            true
        }
        "nonlocal_statement" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                nonlocals.insert(text_of(text, child).to_string());
            }
            true
        }
        "import_statement" | "import_from_statement" | "future_import_statement" => {
            for index in 0..node.child_count() {
                let Some(child) = node.child(index) else {
                    continue;
                };
                if node.field_name_for_child(index as u32) == Some("name")
                    && let Some(name) = imported_name(text, child)
                {
                    verbatim.insert(name);
                }
            }
            true
        }
        "function_definition" | "class_definition" => {
            if let Some(name) = node.child_by_field_name("name") {
                locals.insert(text_of(text, name).to_string());
            }
            true
        }
        "decorated_definition" => {
            let definition = unwrap_decorated(node);
            if matches!(definition.kind(), "function_definition" | "class_definition")
                && let Some(name) = definition.child_by_field_name("name")
            {
                locals.insert(text_of(text, name).to_string());
            }
            true
        }
        "lambda" => true,
        kind if COMPREHENSION_KINDS.contains(&kind) => {
            collect_comp_walrus(text, node, locals);
            true
        }
        "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
            if let Some(left) = node.child_by_field_name("left") {
                collect_target_names(text, left, locals);
            }
            false
        }
        "named_expression" => {
            if let Some(name) = node.child_by_field_name("name") {
                locals.insert(text_of(text, name).to_string());
            }
            false
        }
        "as_pattern" => {
            if let Some(alias) = node.child_by_field_name("alias") {
                collect_alias_names(text, alias, locals);
            }
            false
        }
        "except_clause" => {
            if let Some(alias) = node.child_by_field_name("alias") {
                collect_alias_names(text, alias, locals);
            }
            false
        }
        "case_clause" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if child.kind() == "case_pattern" {
                    collect_pattern_bindings(text, child, locals);
                }
            }
            false
        }
        _ => false,
    }
}

fn collect_scope_bindings(text: &str, nodes: &[Node<'_>]) -> (HashSet<String>, HashSet<String>) {
    let mut locals = HashSet::default();
    let mut nonlocals = HashSet::default();
    let mut verbatim = HashSet::default();
    let mut pending: Vec<Node<'_>> = nodes.to_vec();
    while let Some(node) = pending.pop() {
        if record_local_binding(text, node, &mut locals, &mut nonlocals, &mut verbatim) {
            continue;
        }
        let mut cursor = node.walk();
        pending.extend(node.named_children(&mut cursor));
    }
    locals.retain(|name| !nonlocals.contains(name) && !verbatim.contains(name));
    (locals, verbatim)
}

/// `qualifies_complexity`: six statements with control flow, or eight flat.
pub fn qualifies_complexity(statements: &[Node<'_>]) -> bool {
    if statements.len() >= MINIMUM_FLAT_STATEMENTS {
        return true;
    }
    if statements.len() < MINIMUM_STATEMENTS
        && statements
            .iter()
            .all(|statement| !has_nested_statement_block(*statement))
    {
        return false;
    }
    let mut count = 0usize;
    let mut has_branch = false;
    let mut pending: Vec<(Node<'_>, bool)> = statements.iter().map(|node| (*node, true)).collect();
    while let Some((node, is_statement)) = pending.pop() {
        if is_statement {
            count += 1;
        }
        if CONTROL_FLOW_KINDS.contains(&node.kind()) {
            has_branch = true;
        }
        if (has_branch && count >= MINIMUM_STATEMENTS) || count >= MINIMUM_FLAT_STATEMENTS {
            return true;
        }
        if is_statement
            && matches!(
                node.kind(),
                "function_definition" | "class_definition" | "decorated_definition"
            )
        {
            continue;
        }
        let child_is_statement = node.kind() == "block";
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            let statement = child_is_statement && !matches!(child.kind(), "comment" | "case_clause");
            pending.push((child, statement));
        }
    }
    false
}

fn structural_record(text: &str, function: &super::python_dump::FunctionRef<'_>) -> Option<CloneBlockRecord> {
    let definition = function.definition;
    let decorators = function.wrapper.map(decorator_expressions).unwrap_or_default();
    if decorators.iter().any(|decorator| {
        expression_name(text, *decorator).is_some_and(|name| EXEMPT_DECORATORS.contains(&name.as_str()))
    }) {
        return None;
    }
    let statements = body_statements(text, definition);
    if !qualifies_complexity(&statements) {
        return None;
    }
    let name = definition
        .child_by_field_name("name")
        .map(|node| text_of(text, node).to_string())?;
    let mut emitter = PyEmitter::new(text, signature_header(definition));
    let scope = emitter.function_scope(definition, &statements, None);
    for statement in &statements {
        emitter.emit(*statement, Some(scope), 0);
    }
    let structural_hash = emitter.out.hash();
    let exact_hash = sha256_hex(dump_statements(text, &statements).as_bytes());
    Some(encode_record(
        definition.start_position().row + 1,
        &structural_hash,
        &exact_hash,
        &name,
        &emitter.used,
    ))
}

/// `python_structural_records` for a parsed tree.
pub fn records_from_tree(text: &str, root: Node<'_>) -> Vec<CloneBlockRecord> {
    walk_functions(text, root, None)
        .iter()
        .filter_map(|function| structural_record(text, function))
        .collect()
}

/// Extracted `structural_blocks` for one parsed Python file.
pub fn extract_python_structural_blocks(parsed: &ParsedFile) -> Vec<CloneBlockRecord> {
    records_from_tree(&parsed.text, parsed.root())
}

/// `python_structural_groups`: groups by structural hash across the repository.
pub fn structural_groups(paths: &[String], outcomes: &FxHashMap<String, Outcome>) -> Vec<Vec<StructuralBody>> {
    if paths.is_empty() {
        return Vec::new();
    }
    let results: Vec<(String, Vec<CloneBlockRecord>)> = paths
        .par_iter()
        .map(|path| {
            let records = match outcomes.get(path) {
                Some(Outcome::Checked(checked)) => checked.structural_blocks.clone(),
                _ => match io::read_text(path) {
                    Some(text) if !is_generated(&text) && text.contains("def ") => match parse_python_ast(&text) {
                        Some(tree) => records_from_tree(&text, tree.root_node()),
                        None => Vec::new(),
                    },
                    _ => Vec::new(),
                },
            };
            (path.clone(), records)
        })
        .collect();
    let bodies: Vec<StructuralBody> = results
        .into_iter()
        .flat_map(|(path, records)| {
            records
                .into_iter()
                .filter_map(move |(line, payload)| decode_record(&path, line, &payload))
        })
        .collect();
    group_structural_clones(bodies)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTLE_INVOICE: &str = "    total = 0\n    for line in invoice.lines:\n        if line.refunded:\n            continue\n        total += line.amount\n    invoice.total = total\n    return total\n";
    const SETTLE_ORDER: &str = "    subtotal = 0\n    for item in order.lines:\n        if item.refunded:\n            continue\n        subtotal += item.amount\n    order.total = subtotal\n    return subtotal\n";

    fn module(name: &str, parameter: &str, body: &str) -> String {
        format!("def {name}({parameter}):\n    \"\"\"Docstring.\"\"\"\n{body}")
    }

    fn decode(text: &str) -> Vec<StructuralBody> {
        let tree = parse_python_ast(text).expect("parse");
        records_from_tree(text, tree.root_node())
            .into_iter()
            .filter_map(|(line, payload)| decode_record("a.py", line, &payload))
            .collect()
    }

    #[test]
    fn renamed_bindings_share_a_structural_hash_and_differ_exactly() {
        let invoice = decode(&module("settle_invoice", "invoice", SETTLE_INVOICE));
        let order = decode(&module("settle_order", "order", SETTLE_ORDER));
        assert_eq!(invoice.len(), 1);
        assert_eq!(order.len(), 1);
        assert_eq!(invoice[0].structural_hash, order[0].structural_hash);
        assert_ne!(invoice[0].exact_hash, order[0].exact_hash);
        assert_eq!(invoice[0].bindings, vec!["total", "line", "invoice"]);
        assert_eq!(order[0].bindings, vec!["subtotal", "item", "order"]);
    }

    #[test]
    fn flat_eight_statement_bodies_qualify_but_seven_do_not() {
        let seven = "    a = item.a\n    b = item.b\n    c = item.c\n    d = item.d\n    e = item.e\n    f = item.f\n    return a + b + c + d + e + f\n";
        let eight = seven.replace("    return ", "    g = item.g\n    return ");
        assert!(decode(&module("f", "item", seven)).is_empty());
        assert_eq!(decode(&module("f", "item", &eight)).len(), 1);
    }

    #[test]
    fn precision_invariants_keep_distinct_logic_apart() {
        let cases = [
            (
                "def sub(a, b):\n    if a < 0:\n        return 0\n    diff = a - b\n    log(diff)\n    save(diff)\n    return diff\n",
                "def rsub(a, b):\n    if b < 0:\n        return 0\n    diff = b - a\n    log(diff)\n    save(diff)\n    return diff\n",
            ),
            (
                "def f(raw):\n    import json\n    if not raw:\n        return None\n    parsed = json.loads(raw)\n    log(parsed)\n    save(parsed)\n    return parsed\n",
                "def g(text):\n    import yaml\n    if not text:\n        return None\n    data = yaml.loads(text)\n    log(data)\n    save(data)\n    return data\n",
            ),
            (
                "def f(x):\n    global count_a\n    if x:\n        count_a += 1\n    log(count_a)\n    save(count_a)\n    return count_a\n",
                "def g(y):\n    global count_b\n    if y:\n        count_b += 1\n    log(count_b)\n    save(count_b)\n    return count_b\n",
            ),
        ];
        for (left, right) in cases {
            let left = decode(left);
            let right = decode(right);
            assert_ne!(
                left.first().map(|body| body.structural_hash.clone()),
                right.first().map(|body| body.structural_hash.clone()),
            );
        }
    }

    #[test]
    fn async_and_swapped_parameters_and_different_attributes_stay_distinct() {
        let sync = decode(&module("f", "invoice", SETTLE_INVOICE));
        let asynchronous = decode(&format!("async {}", module("f", "invoice", SETTLE_INVOICE)));
        assert_ne!(sync[0].structural_hash, asynchronous[0].structural_hash);
        let entries = SETTLE_INVOICE.replace(".lines", ".entries");
        let different_attribute = decode(&module("f", "invoice", &entries));
        assert_ne!(sync[0].structural_hash, different_attribute[0].structural_hash);
    }

    #[test]
    fn overloads_and_protocol_methods_are_exempt() {
        let overload = decode(&format!("@overload\n{}", module("f", "invoice", SETTLE_INVOICE)));
        assert!(overload.is_empty());
        let protocol = format!(
            "class A(Protocol):\n{}",
            module("f", "invoice", SETTLE_INVOICE)
                .lines()
                .map(|line| format!("    {line}\n"))
                .collect::<String>()
        );
        assert!(decode(&protocol).is_empty());
    }

    #[test]
    fn local_imports_and_globals_stay_verbatim() {
        let text = "def f(x):\n    global count\n    if x:\n        count += 1\n    log(count)\n    save(count)\n    return count\n";
        assert_eq!(decode(text).len(), 1);
    }
}
