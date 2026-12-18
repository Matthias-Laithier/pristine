use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Tree;

use crate::imports::rust_imports::extract_rust_imports;

type Rows<'a> = BTreeMap<usize, BTreeSet<&'a str>>;

fn imported_name(path: &str) -> Option<&str> {
    let name = path.rsplit("::").next()?.trim_start_matches("r#");
    (!name.is_empty() && name != "self" && name != "*").then_some(name)
}

fn encode(rows: Rows<'_>) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let rows = rows
        .into_iter()
        .map(|(line, names)| {
            let names = names.into_iter().collect::<Vec<_>>().join(",");
            format!("{line}:{names}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("\n{rows}\n")
}

pub(super) fn encoded_imports(text: &str, tree: &Tree) -> String {
    let imports = extract_rust_imports(text, tree);
    let mut rows = Rows::default();
    for import in imports.iter().filter(|import| !import.is_mod_decl && !import.in_test) {
        if let Some(name) = imported_name(&import.path) {
            rows.entry(import.line).or_default().insert(name);
        }
    }
    encode(rows)
}
