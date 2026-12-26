mod generic;
mod leaves;
mod patterns;
mod scopes;
mod statements;

use tree_sitter::{Node, TreeCursor};

use self::generic::emit_generic;
use self::leaves::{emit_attribute, emit_keyword_argument, emit_scope_statement};
use self::patterns::{emit_as_pattern, emit_case_clause};
use self::scopes::{emit_class, emit_comprehension, emit_function, emit_lambda};
use self::statements::{emit_assignment, emit_augmented_assignment, emit_binding};
use super::super::super::python_dump::{push_string_token, text_of};
use super::emitter::{MAX_DEPTH, PyEmitter};
use super::shapes::PyTag;

impl PyEmitter<'_> {
    pub fn emit(&mut self, node: Node<'_>, scope: Option<usize>, depth: usize) {
        let mut cursor = node.walk();
        self.emit_at(&mut cursor, scope, depth);
    }

    pub fn emit_at(&mut self, cursor: &mut TreeCursor<'_>, scope: Option<usize>, depth: usize) {
        if depth > MAX_DEPTH {
            self.out.push("...");
            return;
        }
        let node = cursor.node();
        let kind_id = node.kind_id();
        let tag = self.table.tag(kind_id);
        if self.dispatch_tag(cursor, node, tag, scope, depth) {
            return;
        }
        let kind = self.table.kind_name(kind_id);
        emit_generic(self, cursor, scope, depth, tag, kind);
    }

    fn dispatch_tag(
        &mut self,
        cursor: &mut TreeCursor<'_>,
        node: Node<'_>,
        tag: PyTag,
        scope: Option<usize>,
        depth: usize,
    ) -> bool {
        match tag {
            PyTag::Comment => true,
            PyTag::Identifier => {
                self.bound(scope, text_of(self.text, node));
                true
            }
            PyTag::Attribute => emit_attribute(self, cursor, scope, depth),
            PyTag::KeywordArgument => emit_keyword_argument(self, cursor, scope, depth),
            PyTag::String => self.emit_string(node),
            PyTag::ScopeStatement => emit_scope_statement(self, cursor),
            PyTag::NamedExpression => self.emit_named_expression(cursor, scope, depth),
            _ => self.dispatch_stmt(cursor, node, tag, scope, depth),
        }
    }

    fn dispatch_stmt(
        &mut self,
        cursor: &mut TreeCursor<'_>,
        node: Node<'_>,
        tag: PyTag,
        scope: Option<usize>,
        depth: usize,
    ) -> bool {
        match tag {
            PyTag::RawName => {
                let kind = self.table.kind_name(node.kind_id());
                self.out.pieces(&["(", kind, ":", text_of(self.text, node), ")"]);
            }
            PyTag::Comprehension => emit_comprehension(self, node, scope, depth),
            PyTag::Function => emit_function(self, node, None, scope, depth),
            PyTag::Class => emit_class(self, node, None, scope, depth),
            PyTag::Decorated => return self.emit_decorated(node, scope, depth),
            PyTag::Lambda => emit_lambda(self, node, scope, depth),
            PyTag::Assignment => emit_assignment(self, cursor, scope, depth),
            PyTag::AugmentedAssignment => emit_augmented_assignment(self, cursor, scope, depth),
            PyTag::AsPattern => emit_as_pattern(self, node, scope, depth),
            PyTag::CaseClause => emit_case_clause(self, node, scope, depth),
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
        let definition = self.table.child(node, self.table.fields.definition).unwrap_or(node);
        match self.table.tag(definition.kind_id()) {
            PyTag::Function => emit_function(self, definition, Some(node), scope, depth),
            PyTag::Class => emit_class(self, definition, Some(node), scope, depth),
            _ => return false,
        }
        true
    }

    fn emit_named_expression(&mut self, cursor: &mut TreeCursor<'_>, scope: Option<usize>, depth: usize) -> bool {
        self.out.push("(named_expression");
        if cursor.goto_first_child() {
            self.emit_named_expr_children(cursor, scope, depth + 1);
            cursor.goto_parent();
        }
        self.out.push(")");
        true
    }

    fn emit_named_expr_children(&mut self, cursor: &mut TreeCursor<'_>, scope: Option<usize>, depth: usize) {
        let name_field = self.table.fields.name;
        let value_field = self.table.fields.value;
        loop {
            let field = cursor.field_id();
            if field.is_some() && field == name_field {
                emit_binding(self, cursor, scope, depth);
            } else if field.is_some() && field == value_field {
                self.emit_at(cursor, scope, depth);
            }
            if !cursor.goto_next_sibling() {
                break;
            }
        }
    }
}
