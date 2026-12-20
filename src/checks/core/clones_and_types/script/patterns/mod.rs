mod locals;

use std::fmt::Write as _;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

pub(super) use locals::{collect_block_lexical_locals, collect_for_loop_locals};
pub use locals::{collect_function_locals, qualifies_script_complexity};

use super::node_str;
use super::shapes::for_each_named_child;

pub fn write_pattern<'a>(out: &mut String, content: &'a [u8], node: Node<'_>, names: &mut Vec<&'a str>) {
    match node.kind() {
        "identifier" => write_identifier(out, content, node, names),
        "shorthand_property_identifier_pattern" => {
            let text = node_str(content, node);
            names.push(text);
            put(out, text);
            put_index(out, ":", names.len() - 1);
        }
        "required_parameter" | "optional_parameter" => write_parameter(out, content, node, names),
        "assignment_pattern" | "object_assignment_pattern" => write_assignment_pattern(out, content, node, names),
        "pair_pattern" => write_pair_pattern(out, content, node, names),
        "object_pattern" | "array_pattern" => write_group_pattern(out, content, node, names),
        "rest_pattern" => write_rest_pattern(out, content, node, names),
        kind => put(out, kind),
    }
}

pub fn extract_params<'a>(content: &'a [u8], function: Node<'_>) -> (Vec<&'a str>, String) {
    let is_async = has_token(content, function, "async");
    let is_generator = function.kind().contains("generator") || has_token(content, function, "*");
    let mut names = Vec::new();
    let mut header = String::with_capacity(24);
    header.push_str(if is_async { "async:" } else { "sync:" });
    header.push_str(if is_generator { "gen(" } else { "fn(" });
    let mut first = true;
    if let Some(formal) = function.child_by_field_name("parameters") {
        for_each_named_child(formal, |child| {
            append_pattern(&mut header, &mut first, content, child, &mut names);
        });
    } else if let Some(single) = function.child_by_field_name("parameter") {
        append_pattern(&mut header, &mut first, content, single, &mut names);
    }
    header.push(')');
    (names, header)
}

fn pattern_child_field(kind: &str) -> Option<&'static str> {
    match kind {
        "required_parameter" | "optional_parameter" => Some("pattern"),
        "assignment_pattern" | "object_assignment_pattern" => Some("left"),
        "pair_pattern" => Some("value"),
        _ => None,
    }
}

pub fn collect_pattern_names_into<'a>(content: &'a [u8], node: Option<Node<'_>>, out: &mut FxHashSet<&'a str>) {
    let Some(node) = node else {
        return;
    };
    let kind = node.kind();
    if let Some(field) = pattern_child_field(kind) {
        collect_pattern_names_into(content, node.child_by_field_name(field), out);
        return;
    }
    match kind {
        "identifier" => {
            let text = node_str(content, node);
            if text != "this" {
                out.insert(text);
            }
        }
        "shorthand_property_identifier_pattern" => {
            out.insert(node_str(content, node));
        }
        "object_pattern" | "array_pattern" => {
            for_each_named_child(node, |child| collect_pattern_names_into(content, Some(child), out));
        }
        "rest_pattern" if node.named_child_count() > 0 => {
            collect_pattern_names_into(content, node.named_child(0), out);
        }
        _ => {}
    }
}

pub fn collect_pattern_names<'a>(content: &'a [u8], node: Option<Node<'_>>) -> FxHashSet<&'a str> {
    let mut out = FxHashSet::default();
    collect_pattern_names_into(content, node, &mut out);
    out
}

fn write_identifier<'a>(out: &mut String, content: &'a [u8], node: Node<'_>, names: &mut Vec<&'a str>) {
    let text = node_str(content, node);
    if text == "this" {
        put(out, "this");
        return;
    }
    names.push(text);
    put_index(out, "", names.len() - 1);
}

fn write_parameter<'a>(out: &mut String, content: &'a [u8], node: Node<'_>, names: &mut Vec<&'a str>) {
    if let Some(pattern) = node.child_by_field_name("pattern") {
        write_pattern(out, content, pattern, names);
    }
    if node.kind() == "optional_parameter" {
        put(out, "?");
    }
}

fn write_assignment_pattern<'a>(out: &mut String, content: &'a [u8], node: Node<'_>, names: &mut Vec<&'a str>) {
    if let Some(left) = node.child_by_field_name("left") {
        write_pattern(out, content, left, names);
        put(out, "=");
    }
}

fn write_pair_pattern<'a>(out: &mut String, content: &'a [u8], node: Node<'_>, names: &mut Vec<&'a str>) {
    if let Some(key) = node.child_by_field_name("key") {
        put(out, node_str(content, key));
    }
    put(out, ":");
    if let Some(value) = node.child_by_field_name("value") {
        write_pattern(out, content, value, names);
    }
}

fn write_group_pattern<'a>(out: &mut String, content: &'a [u8], node: Node<'_>, names: &mut Vec<&'a str>) {
    let (open, close) = if node.kind() == "object_pattern" {
        ("{", "}")
    } else {
        ("[", "]")
    };
    put(out, open);
    let mut first = true;
    for_each_named_child(node, |child| {
        if !first {
            put(out, ",");
        }
        first = false;
        write_pattern(out, content, child, names);
    });
    put(out, close);
}

fn write_rest_pattern<'a>(out: &mut String, content: &'a [u8], node: Node<'_>, names: &mut Vec<&'a str>) {
    put(out, "...");
    if let Some(child) = node.named_child(0) {
        write_pattern(out, content, child, names);
    }
}

fn append_pattern<'a>(
    header: &mut String,
    first: &mut bool,
    content: &'a [u8],
    node: Node<'_>,
    names: &mut Vec<&'a str>,
) {
    if *first {
        *first = false;
    } else {
        header.push(',');
    }
    write_pattern(header, content, node, names);
}

fn has_token(content: &[u8], node: Node<'_>, token: &str) -> bool {
    (0..node.child_count()).any(|index| {
        node.child(index)
            .is_some_and(|child| !child.is_named() && node_str(content, child) == token)
    })
}

fn put(out: &mut String, text: &str) {
    out.push_str(text);
}

fn put_index(out: &mut String, prefix: &str, index: usize) {
    out.push_str(prefix);
    let _ = write!(out, "p{index}");
}
