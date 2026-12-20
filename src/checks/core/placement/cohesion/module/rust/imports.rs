use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use tree_sitter::Tree;

use crate::imports::rust_imports::collect_non_test_use_leaves;

type Rows<'a> = BTreeMap<usize, BTreeSet<&'a str>>;

fn append_row(out: &mut String, line: usize, names: BTreeSet<&str>) {
    let _ = write!(out, "{line}:");
    for (index, name) in names.into_iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(name);
    }
}

fn encode(rows: Rows<'_>) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(rows.len() * 24 + 2);
    out.push('\n');
    for (index, (line, names)) in rows.into_iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        append_row(&mut out, line, names);
    }
    out.push('\n');
    out
}

pub(super) fn encoded_imports(text: &str, tree: &Tree) -> String {
    encode(collect_non_test_use_leaves(text, tree))
}
