mod scopes;
mod statements;

use tree_sitter::Node;

use self::scopes::{emit_class, emit_comprehension, emit_function, emit_lambda};
use self::statements::{
    emit_as_pattern, emit_assignment, emit_attribute, emit_augmented_assignment, emit_binding, emit_case_clause,
    emit_keyword_argument, emit_scope_statement,
};
use super::super::super::python_dump::{has_token, push_string_token, text_of, unwrap_decorated};
use super::emitter::{MAX_DEPTH, PyEmitter};

const COMMENT_KIND: &str = "comment";
const FUNCTION_KIND: &str = "function_definition";
const CLASS_KIND: &str = "class_definition";
const DECORATED_KIND: &str = "decorated_definition";
const CASE_CLAUSE: &str = "case_clause";
const RAW_NAME_KINDS: &[&str] = &["dotted_name", "aliased_import", "relative_import", "wildcard_import"];
const COMPREHENSION_KINDS: &[&str] = &[
    "list_comprehension",
    "set_comprehension",
    "dictionary_comprehension",
    "generator_expression",
];

impl PyEmitter<'_> {
    pub fn emit(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        if depth > MAX_DEPTH {
            self.out.push("...");
            return;
        }
        if self.emit_special(node, scope, depth) {
            return;
        }
        let kind = node.kind();
        if RAW_NAME_KINDS.contains(&kind) {
            self.out.pieces(&["(", kind, ":", text_of(self.text, node), ")"]);
            return;
        }
        if COMPREHENSION_KINDS.contains(&kind) {
            emit_comprehension(self, node, scope, depth);
            return;
        }
        self.emit_generic(node, scope, depth, kind);
    }

    fn emit_special(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) -> bool {
        self.emit_leaf(node, scope, depth) || self.emit_statement(node, scope, depth)
    }

    fn emit_leaf(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) -> bool {
        match node.kind() {
            COMMENT_KIND => true,
            "identifier" => {
                self.bound(scope, text_of(self.text, node));
                true
            }
            "attribute" => emit_attribute(self, node, scope, depth),
            "keyword_argument" => emit_keyword_argument(self, node, scope, depth),
            "string" => self.emit_string(node),
            "global_statement" | "nonlocal_statement" => emit_scope_statement(self, node),
            "named_expression" => self.emit_named_expression(node, scope, depth),
            _ => false,
        }
    }

    fn emit_statement(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) -> bool {
        match node.kind() {
            FUNCTION_KIND => emit_function(self, node, None, scope, depth),
            CLASS_KIND => emit_class(self, node, None, scope, depth),
            DECORATED_KIND => return self.emit_decorated(node, scope, depth),
            "lambda" => emit_lambda(self, node, scope, depth),
            "assignment" => emit_assignment(self, node, scope, depth),
            "augmented_assignment" => emit_augmented_assignment(self, node, scope, depth),
            "as_pattern" => emit_as_pattern(self, node, scope, depth),
            CASE_CLAUSE => emit_case_clause(self, node, scope, depth),
            _ => return false,
        }
        true
    }

    fn emit_string(&mut self, node: Node<'_>) -> bool {
        if !push_string_token(self.text, node, &mut self.str_buf) {
            return false;
        }
        self.out.push(&self.str_buf);
        true
    }

    fn emit_decorated(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) -> bool {
        let definition = unwrap_decorated(node);
        match definition.kind() {
            FUNCTION_KIND => emit_function(self, definition, Some(node), scope, depth),
            CLASS_KIND => emit_class(self, definition, Some(node), scope, depth),
            _ => return false,
        }
        true
    }

    fn emit_named_expression(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) -> bool {
        self.out.push("(named_expression");
        if let Some(name) = node.child_by_field_name("name") {
            emit_binding(self, name, scope, depth + 1);
        }
        if let Some(value) = node.child_by_field_name("value") {
            self.emit(value, scope, depth + 1);
        }
        self.out.push(")");
        true
    }

    fn emit_generic(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize, kind: &str) {
        let marker = operator_marker(node, kind);
        if node.child_count() == 0 && marker.is_none() {
            self.out.pieces(&["(", kind, ":", text_of(self.text, node), ")"]);
            return;
        }
        let mark = self.out.mark();
        self.out.pieces(&["(", kind]);
        if let Some(marker) = marker {
            self.out.push(marker);
        }
        let (named, field_token) = self.emit_children(node, scope, depth, kind);
        if named || field_token || marker.is_some() {
            self.out.push(")");
            return;
        }
        self.out.rollback(mark);
        self.out.pieces(&["(", kind, ":", text_of(self.text, node), ")"]);
    }

    fn emit_children(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize, kind: &str) -> (bool, bool) {
        let mut named = false;
        let mut field_token = false;
        let mut cursor = node.walk();
        let mut advanced = cursor.goto_first_child();
        while advanced {
            let (child_named, child_field) = self.emit_child(cursor.node(), cursor.field_name(), scope, depth, kind);
            named |= child_named;
            field_token |= child_field;
            advanced = cursor.goto_next_sibling();
        }
        (named, field_token)
    }

    fn emit_child(
        &mut self,
        child: Node<'_>,
        field: Option<&str>,
        scope: Option<usize>,
        depth: usize,
        kind: &str,
    ) -> (bool, bool) {
        let named = child.is_named();
        let skipped = child.kind_id() == self.symbols.comment || child.kind_id() == self.symbols.semicolon;
        let field_token = field.is_some() && !named && !skipped;
        if skipped {
            return (named, field_token);
        }
        if !named {
            if field.is_some() {
                self.out.pieces(&["op:", text_of(self.text, child)]);
            }
            return (named, field_token);
        }
        if binds_field(field, kind) {
            emit_binding(self, child, scope, depth + 1);
        } else {
            self.emit(child, scope, depth + 1);
        }
        (named, field_token)
    }
}

fn operator_marker(node: Node<'_>, kind: &str) -> Option<&'static str> {
    if kind == "yield" && has_token(node, "from") {
        return Some("from");
    }
    if matches!(kind, "for_statement" | "with_statement" | "for_in_clause") && has_token(node, "async") {
        return Some("async");
    }
    None
}

fn binds_field(field: Option<&str>, kind: &str) -> bool {
    (field == Some("left") && matches!(kind, "for_statement" | "for_in_clause"))
        || (field == Some("alias") && kind == "except_clause")
}
