use std::sync::LazyLock;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::declarations::ActiveItem;
use crate::syntax::splat::{KindSet, next_bounded};
use crate::syntax::{Language, kind_id_for, node_text};

struct RefKinds {
    identifier: u16,
    type_identifier: u16,
    skipped: KindSet,
}

fn ref_kinds() -> &'static RefKinds {
    static KINDS: LazyLock<RefKinds> = LazyLock::new(|| {
        let lang = Language::Rust.ts_language();
        RefKinds {
            identifier: kind_id_for(Language::Rust, "identifier"),
            type_identifier: kind_id_for(Language::Rust, "type_identifier"),
            skipped: KindSet::from_kinds(
                &lang,
                &[
                    "line_comment",
                    "block_comment",
                    "doc_comment",
                    "string_literal",
                    "raw_string_literal",
                    "char_literal",
                    "integer_literal",
                    "float_literal",
                ],
            ),
        }
    });
    &KINDS
}

fn record_ref<'a>(
    text: &'a str,
    node: Node<'_>,
    id: u16,
    k: &RefKinds,
    declared: &FxHashSet<&'a str>,
    seen: &mut FxHashSet<&'a str>,
    out: &mut Vec<&'a str>,
) {
    if id != k.identifier && id != k.type_identifier {
        return;
    }
    let name = node_text(text, node).trim_start_matches("r#");
    if declared.contains(name) && seen.insert(name) {
        out.push(name);
    }
}

fn collect_subtree_refs<'a>(
    text: &'a str,
    root: Node<'_>,
    declared: &FxHashSet<&'a str>,
    seen: &mut FxHashSet<&'a str>,
    out: &mut Vec<&'a str>,
) {
    let k = ref_kinds();
    let mut cursor = root.walk();
    let mut depth: usize = 0;
    while seen.len() < declared.len() {
        let node = cursor.node();
        let id = node.kind_id();
        record_ref(text, node, id, k, declared, seen, out);
        if node.child_count() > 0 && !k.skipped.contains(id) && cursor.goto_first_child() {
            depth += 1;
            continue;
        }
        if !next_bounded(&mut cursor, &mut depth, 0) {
            break;
        }
    }
}

pub(super) fn collect_references<'a>(
    text: &'a str,
    item: &ActiveItem<'_>,
    declared: &FxHashSet<&'a str>,
    seen: &mut FxHashSet<&'a str>,
    out: &mut Vec<&'a str>,
) {
    seen.clear();
    out.clear();
    collect_subtree_refs(text, item.node, declared, seen, out);
    for &attr in &item.attrs {
        collect_subtree_refs(text, attr, declared, seen, out);
    }
}
