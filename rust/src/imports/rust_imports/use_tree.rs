use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use memchr::memmem;
use tree_sitter::{Node, Tree};

use super::declarations::{attribute_mentions_test, push_segments};
use super::signals::{ImportKinds, import_kinds};
use crate::reports::outcomes::RustImport;
use crate::syntax::{Language, kind_id_for, node_text};

struct UseTreeKinds {
    use_list: u16,
    scoped_use_list: u16,
    use_as_clause: u16,
    use_wildcard: u16,
}

fn use_tree_kinds() -> &'static UseTreeKinds {
    static KINDS: LazyLock<UseTreeKinds> = LazyLock::new(|| UseTreeKinds {
        use_list: kind_id_for(Language::Rust, "use_list"),
        scoped_use_list: kind_id_for(Language::Rust, "scoped_use_list"),
        use_as_clause: kind_id_for(Language::Rust, "use_as_clause"),
        use_wildcard: kind_id_for(Language::Rust, "use_wildcard"),
    });
    &KINDS
}

pub(super) fn record_use(node: Node<'_>, text: &str, in_test: bool, out: &mut Vec<RustImport>) {
    let Some(argument) = node.child_by_field_name("argument") else {
        return;
    };
    let line = node.start_position().row + 1;
    let mut prefix = Vec::with_capacity(8);
    flatten_use(argument, text, &mut prefix, &mut |segs| {
        if !segs.is_empty() {
            out.push(RustImport {
                line,
                path: segs.join("::"),
                is_mod_decl: false,
                in_test,
            });
        }
    });
}

fn record_use_leaves<'a>(node: Node<'_>, text: &'a str, rows: &mut BTreeMap<usize, BTreeSet<&'a str>>) {
    let Some(argument) = node.child_by_field_name("argument") else {
        return;
    };
    let line = node.start_position().row + 1;
    let mut prefix = Vec::with_capacity(8);
    flatten_use(argument, text, &mut prefix, &mut |segs| {
        if let Some(&name) = segs.last()
            && !name.is_empty()
            && name != "self"
            && name != "*"
        {
            rows.entry(line).or_default().insert(name);
        }
    });
}

pub(crate) fn collect_non_test_use_leaves<'a>(text: &'a str, tree: &Tree) -> BTreeMap<usize, BTreeSet<&'a str>> {
    let mut rows = BTreeMap::new();
    if memmem::find(text.as_bytes(), b"use").is_none() {
        return rows;
    }
    collect_use_scope(tree.root_node(), text, import_kinds(), &mut rows);
    rows
}

fn dispatch_use_child<'a>(
    child: Node<'_>,
    id: u16,
    text: &'a str,
    k: &ImportKinds,
    rows: &mut BTreeMap<usize, BTreeSet<&'a str>>,
) {
    if id == k.use_decl {
        record_use_leaves(child, text, rows);
        return;
    }
    let bytes = text.as_bytes();
    if id == k.mod_item {
        if let Some(body) = child.child_by_field_name("body")
            && memmem::find(&bytes[body.start_byte()..body.end_byte()], b"use").is_some()
        {
            collect_use_scope(body, text, k, rows);
        }
        return;
    }
    if k.containers.contains(id) && memmem::find(&bytes[child.start_byte()..child.end_byte()], b"use").is_some() {
        collect_use_scope(child, text, k, rows);
    }
}

fn collect_use_scope<'a>(
    node: Node<'_>,
    text: &'a str,
    k: &ImportKinds,
    rows: &mut BTreeMap<usize, BTreeSet<&'a str>>,
) {
    let mut cursor = node.walk();
    let mut pending_test = false;
    for child in node.named_children(&mut cursor) {
        let id = child.kind_id();
        if id == k.inner_attr && attribute_mentions_test(node_text(text, child)) {
            return;
        }
        if id == k.inner_attr || k.comments.contains(id) {
            continue;
        }
        if id == k.attr {
            pending_test = pending_test || attribute_mentions_test(node_text(text, child));
            continue;
        }
        let in_test = pending_test;
        pending_test = false;
        if !in_test {
            dispatch_use_child(child, id, text, k, rows);
        }
    }
}

fn flatten_list<'a>(node: Node<'_>, text: &'a str, prefix: &mut Vec<&'a str>, emit: &mut impl FnMut(&[&'a str])) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        flatten_use(child, text, prefix, emit);
    }
}

fn flatten_scoped<'a>(node: Node<'_>, text: &'a str, prefix: &mut Vec<&'a str>, emit: &mut impl FnMut(&[&'a str])) {
    if let Some(path) = node.child_by_field_name("path") {
        push_segments(path, text, prefix);
    }
    if let Some(list) = node.child_by_field_name("list") {
        flatten_use(list, text, prefix, emit);
    }
}

fn flatten_wildcard<'a>(node: Node<'_>, text: &'a str, prefix: &mut Vec<&'a str>, emit: &mut impl FnMut(&[&'a str])) {
    let mut cursor = node.walk();
    if let Some(path) = node.named_children(&mut cursor).next() {
        push_segments(path, text, prefix);
    }
    emit(prefix);
}

fn flatten_use<'a>(node: Node<'_>, text: &'a str, prefix: &mut Vec<&'a str>, emit: &mut impl FnMut(&[&'a str])) {
    let base = prefix.len();
    let (id, k) = (node.kind_id(), use_tree_kinds());
    if id == k.use_list {
        flatten_list(node, text, prefix, emit);
    } else if id == k.scoped_use_list {
        flatten_scoped(node, text, prefix, emit);
    } else if id == k.use_as_clause {
        if let Some(path) = node.child_by_field_name("path") {
            flatten_use(path, text, prefix, emit);
        }
    } else if id == k.use_wildcard {
        flatten_wildcard(node, text, prefix, emit);
    } else {
        push_segments(node, text, prefix);
        emit(prefix);
    }
    prefix.truncate(base);
}
