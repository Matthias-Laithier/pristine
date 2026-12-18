use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::rust_imports::extract_rust_imports;
use crate::syntax::parsing::compact_str;
use crate::syntax::{Language, named_children, node_text, parse_tree};
use rustc_hash::FxHashSet;
use tree_sitter::Node;

fn visible_module(node: &Node<'_>, text: &str) -> bool {
    node.kind() == "mod_item" && compact_str(node_text(text, *node)).starts_with("pub")
}

fn collect_reexports(node: Node<'_>, text: &str, exports: &mut FxHashSet<String>) {
    match node.kind() {
        "use_as_clause" => {
            if let Some(alias) = node.child_by_field_name("alias") {
                exports.insert(node_text(text, alias).to_string());
            }
        }
        "scoped_identifier" => {
            if let Some(name) = node.child_by_field_name("name") {
                exports.insert(node_text(text, name).to_string());
            }
        }
        "identifier" => {
            exports.insert(node_text(text, node).to_string());
        }
        "scoped_use_list" => {
            if let Some(list) = node.child_by_field_name("list") {
                collect_reexports(list, text, exports);
            }
        }
        "use_wildcard" => {}
        _ => {
            for child in named_children(node) {
                collect_reexports(child, text, exports);
            }
        }
    }
}

fn record_public_use(node: Node<'_>, text: &str, exports: &mut FxHashSet<String>) -> bool {
    if node.kind() != "use_declaration" || !compact_str(node_text(text, node)).starts_with("pubuse") {
        return false;
    }
    if let Some(argument) = node.child_by_field_name("argument") {
        collect_reexports(argument, text, exports);
    }
    true
}

pub fn rust_facade_exports(text: &str) -> Option<FxHashSet<String>> {
    if !text.contains("pub") || !text.contains("use") {
        return None;
    }
    let tree = parse_tree(Language::Rust, text.as_bytes())?;
    let nodes = named_children(tree.root_node());
    if nodes.iter().any(|node| visible_module(node, text)) {
        return None;
    }
    let mut exports = FxHashSet::default();
    let mut found = false;
    for node in nodes {
        found |= record_public_use(node, text, &mut exports);
    }
    found.then_some(exports)
}

fn module_path(directory: &str) -> Option<String> {
    if directory == "." || directory == "src" || directory.ends_with("/src") {
        return Some(String::from("crate"));
    }
    let relative = directory
        .strip_prefix("src/")
        .or_else(|| directory.split_once("/src/").map(|(_, relative)| relative))?;
    let mut module = String::from("crate");
    for part in relative.split('/') {
        module.push_str("::");
        module.push_str(part);
    }
    Some(module)
}

fn uses_export(path: &str, module: &str, exports: &FxHashSet<String>) -> bool {
    let Some(rest) = path.strip_prefix(module).and_then(|rest| rest.strip_prefix("::")) else {
        return false;
    };
    !rest.contains("::") && exports.contains(rest)
}

pub fn uses_rust_facade(source: &SourceFile, edge: &ImportEdge, facade_dir: &str, exports: &FxHashSet<String>) -> bool {
    if exports.is_empty() {
        return false;
    }
    let Some(module) = module_path(facade_dir) else {
        return false;
    };
    let Some(tree) = parse_tree(Language::Rust, source.text().as_bytes()) else {
        return false;
    };
    extract_rust_imports(source.text(), &tree)
        .iter()
        .any(|import| import.line == edge.line && !import.is_mod_decl && uses_export(&import.path, &module, exports))
}
