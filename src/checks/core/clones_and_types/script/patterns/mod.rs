mod locals;

use std::fmt::Write as _;

use tree_sitter::Node;

use crate::syntax::fields::child_by_field_id;

pub(super) use locals::{collect_block_lexical_locals, collect_for_loop_locals, collect_pattern_names};
pub use locals::{collect_function_locals, qualifies_script_complexity};

use super::node_str;
use super::shapes::{ShapeTable, for_each_named_child};

struct PatternWriter<'a, 'b> {
    out: &'b mut String,
    text: &'a str,
    table: &'b ShapeTable,
    names: &'b mut Vec<&'a str>,
}

impl<'a> PatternWriter<'a, '_> {
    fn write(&mut self, node: Node<'_>) {
        match self.table.kind_name(node.kind_id()) {
            "identifier" => self.write_identifier(node),
            "shorthand_property_identifier_pattern" => self.write_shorthand(node),
            "required_parameter" | "optional_parameter" => self.write_parameter(node),
            "assignment_pattern" | "object_assignment_pattern" => self.write_assignment(node),
            "pair_pattern" => self.write_pair(node),
            "object_pattern" | "array_pattern" => self.write_group(node),
            "rest_pattern" => self.write_rest(node),
            kind => self.out.push_str(kind),
        }
    }

    fn write_identifier(&mut self, node: Node<'_>) {
        let ident = node_str(self.text, node);
        if ident == "this" {
            self.out.push_str("this");
            return;
        }
        self.names.push(ident);
        put_index(self.out, "", self.names.len() - 1);
    }

    fn write_shorthand(&mut self, node: Node<'_>) {
        let ident = node_str(self.text, node);
        self.names.push(ident);
        self.out.push_str(ident);
        put_index(self.out, ":", self.names.len() - 1);
    }

    fn write_parameter(&mut self, node: Node<'_>) {
        if let Some(pattern) = child_by_field_id(node, self.table.field_pattern) {
            self.write(pattern);
        }
        if self.table.kind_name(node.kind_id()) == "optional_parameter" {
            self.out.push('?');
        }
    }

    fn write_assignment(&mut self, node: Node<'_>) {
        if let Some(left) = child_by_field_id(node, self.table.field_left) {
            self.write(left);
            self.out.push('=');
        }
    }

    fn write_pair(&mut self, node: Node<'_>) {
        if let Some(key) = child_by_field_id(node, self.table.field_key) {
            self.out.push_str(node_str(self.text, key));
        }
        self.out.push(':');
        if let Some(value) = child_by_field_id(node, self.table.field_value) {
            self.write(value);
        }
    }

    fn write_group(&mut self, node: Node<'_>) {
        let is_object = self.table.kind_name(node.kind_id()) == "object_pattern";
        self.out.push(if is_object { '{' } else { '[' });
        let mut first = true;
        for_each_named_child(node, |child| {
            append_pattern(self, &mut first, child);
        });
        self.out.push(if is_object { '}' } else { ']' });
    }

    fn write_rest(&mut self, node: Node<'_>) {
        self.out.push_str("...");
        if let Some(child) = node.named_child(0) {
            self.write(child);
        }
    }
}

pub fn extract_params<'a>(text: &'a str, function: Node<'_>, table: &ShapeTable) -> (Vec<&'a str>, String) {
    let is_async = has_token(text, function, "async");
    let is_generator = table.kind_name(function.kind_id()).contains("generator") || has_token(text, function, "*");
    let mut names = Vec::new();
    let mut header = String::with_capacity(24);
    header.push_str(if is_async { "async:" } else { "sync:" });
    header.push_str(if is_generator { "gen(" } else { "fn(" });
    let mut writer = PatternWriter {
        out: &mut header,
        text,
        table,
        names: &mut names,
    };
    let mut first = true;
    if let Some(formal) = child_by_field_id(function, table.field_parameters) {
        for_each_named_child(formal, |child| append_pattern(&mut writer, &mut first, child));
    } else if let Some(single) = child_by_field_id(function, table.field_parameter) {
        append_pattern(&mut writer, &mut first, single);
    }
    header.push(')');
    (names, header)
}

fn append_pattern(writer: &mut PatternWriter<'_, '_>, first: &mut bool, node: Node<'_>) {
    if *first {
        *first = false;
    } else {
        writer.out.push(',');
    }
    writer.write(node);
}

fn has_token(text: &str, node: Node<'_>, token: &str) -> bool {
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return false;
    }
    loop {
        let child = cursor.node();
        if !child.is_named() && node_str(text, child) == token {
            return true;
        }
        if !cursor.goto_next_sibling() {
            return false;
        }
    }
}

fn put_index(out: &mut String, prefix: &str, index: usize) {
    out.push_str(prefix);
    let _ = write!(out, "p{index}");
}
