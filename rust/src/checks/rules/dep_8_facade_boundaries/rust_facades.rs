use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::rust_imports::{RustImport, extract_rust_imports};
use crate::syntax::parsing::compact_str;
use crate::syntax::rust_test_scope::lexer::{Lexer, Token};
use crate::syntax::{Language, named_children, node_text, parse_tree};
use rustc_hash::FxHashSet;
use tree_sitter::Node;

fn skip_parens(lexer: &mut Lexer<'_>) {
    let mut depth = 1usize;
    while depth > 0 {
        match lexer.next_token() {
            Some(Token::LParen) => depth += 1,
            Some(Token::RParen) => depth -= 1,
            None => break,
            _ => {}
        }
    }
}

fn check_pub_item(lexer: &mut Lexer<'_>, has_pub_use: &mut bool) -> bool {
    match lexer.peek_token() {
        Some(Token::Ident("use")) => {
            *has_pub_use = true;
            false
        }
        Some(Token::Ident("mod")) => true,
        Some(Token::LParen) => {
            lexer.next_token();
            skip_parens(lexer);
            lexer.peek_token() == Some(Token::Ident("mod"))
        }
        _ => false,
    }
}

fn has_facade_candidate(text: &str) -> bool {
    let mut lexer = Lexer::new(text);
    let mut depth = 0usize;
    let mut has_pub_use = false;
    while let Some(token) = lexer.next_token() {
        match token {
            Token::LBrace | Token::LParen | Token::LBracket => depth += 1,
            Token::RBrace | Token::RParen | Token::RBracket => depth = depth.saturating_sub(1),
            Token::Ident("pub") if depth == 0 && check_pub_item(&mut lexer, &mut has_pub_use) => return false,
            _ => {}
        }
    }
    has_pub_use
}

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
    if !text.contains("pub") || !text.contains("use") || !has_facade_candidate(text) {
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

pub fn parse_rust_imports(source: &SourceFile) -> Vec<RustImport> {
    parse_tree(Language::Rust, source.text().as_bytes())
        .map(|tree| extract_rust_imports(source.text(), &tree))
        .unwrap_or_default()
}

pub fn uses_rust_facade_imports(
    imports: &[RustImport],
    edge: &ImportEdge,
    facade_dir: &str,
    exports: &FxHashSet<String>,
) -> bool {
    if exports.is_empty() {
        return false;
    }
    let Some(module) = module_path(facade_dir) else {
        return false;
    };
    imports
        .iter()
        .any(|import| import.line == edge.line && !import.is_mod_decl && uses_export(&import.path, &module, exports))
}
