use crate::files::path_roles::{PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material, is_test_path};
use crate::imports::edges::SourceFile;
pub use crate::imports::paths::basename as path_name;
use crate::imports::paths::dirname;
use crate::reports::outcomes::Outcome;
pub(crate) use crate::syntax::children_by_field as field_children;
use crate::syntax::node_text;
pub type Sources = FxHashMap<String, SourceFile>;
pub type Outcomes = FxHashMap<String, Outcome>;
use regex::{Captures, Regex, RegexBuilder};
use rustc_hash::FxHashMap;
use std::sync::LazyLock;
use tree_sitter::Node;
pub static SCRIPT_NOISE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    RegexBuilder::new(r#"//[^\n]*|/\*.*?\*/|'(?:\\.|[^'\\\n])*'|"(?:\\.|[^"\\\n])*"|`(?:\\.|[^`\\])*`"#)
        .dot_matches_new_line(true)
        .build()
        .ok()
});
pub fn dotted_name(text: &str, node: Node<'_>) -> Option<String> {
    match node.kind() {
        "identifier" => Some(node_text(text, node).to_string()),
        "attribute" => {
            let object = node.child_by_field_name("object")?;
            let attribute = node.child_by_field_name("attribute")?;
            Some(format!("{}.{}", dotted_name(text, object)?, node_text(text, attribute)))
        }
        _ => None,
    }
}
pub fn import_name<'a>(text: &'a str, node: Node<'_>) -> Option<(&'a str, &'a str)> {
    if node.kind() != "aliased_import" {
        let name = node_text(text, node);
        return Some((name, name));
    }
    let imported = node.child_by_field_name("name")?;
    let alias = node.child_by_field_name("alias")?;
    Some((node_text(text, alias), node_text(text, imported)))
}
pub fn import_name_pairs<'a>(text: &'a str, node: Node<'_>) -> Vec<(&'a str, &'a str)> {
    field_children(node, "name")
        .into_iter()
        .filter_map(|name| import_name(text, name))
        .filter(|(local, _)| *local != "*")
        .collect()
}
pub fn python_module_prefix(text: &str, node: Node<'_>) -> String {
    let raw_module = if node.kind() == "future_import_statement" {
        "__future__"
    } else {
        node.child_by_field_name("module_name")
            .map(|module| node_text(text, module))
            .unwrap_or("")
    };
    let level = raw_module.bytes().take_while(|byte| *byte == b'.').count();
    let module = raw_module.trim_start_matches('.');
    if level == 0 && !module.is_empty() {
        format!("{module}.")
    } else {
        String::new()
    }
}
pub fn dir_of(path: &str) -> String {
    match dirname(path) {
        "" => String::from("."),
        directory => directory.to_string(),
    }
}
pub fn python_string_value(text: &str, node: Node<'_>) -> Option<String> {
    if node.kind() != "string" {
        return None;
    }
    let mut cursor = node.walk();
    if node
        .named_children(&mut cursor)
        .any(|child| child.kind() == "interpolation")
    {
        return None;
    }
    let raw = node_text(text, node);
    let quote_index = raw.find(['\'', '"'])?;
    if raw[..quote_index].bytes().any(|byte| b"bBfF".contains(&byte)) {
        return None;
    }
    let quote = raw.as_bytes()[quote_index];
    let rest = &raw[quote_index..];
    let triple = rest.as_bytes().get(..3) == Some([quote, quote, quote].as_slice());
    let delimiter = if triple { 3 } else { 1 };
    if rest.len() < delimiter * 2 {
        return None;
    }
    let end = rest.len() - delimiter;
    Some(unescape_python_string(&rest[delimiter..end]))
}
pub fn qualify(name: &str, bindings: &FxHashMap<String, String>) -> Option<String> {
    let (head, dot, rest) = match name.find('.') {
        Some(index) => (&name[..index], ".", &name[index + 1..]),
        None => (name, "", ""),
    };
    let base = bindings.get(head)?;
    Some(format!("{base}{dot}{rest}"))
}
pub fn preserve_newlines(captures: &Captures<'_>) -> String {
    "\n".repeat(captures[0].matches('\n').count())
}
#[derive(Default)]
pub struct TestCache {
    paths: FxHashMap<String, bool>,
    directories: FxHashMap<String, bool>,
}
impl TestCache {
    pub fn is_test(&mut self, path: &str) -> bool {
        if let Some(cached) = self.paths.get(path) {
            return *cached;
        }
        let result = self.classify(path);
        self.paths.insert(path.to_string(), result);
        result
    }
    fn classify(&mut self, path: &str) -> bool {
        if path.contains("//") || path.ends_with('/') {
            return is_test_path(path);
        }
        let slash = path.rfind('/');
        let name = slash.map_or(path, |index| &path[index + 1..]);
        if name == PYTEST_CONFTEST
            || ((name.contains("test") || name.contains(".spec.")) && TEST_FILE_NAME.is_match(name))
        {
            return true;
        }
        let Some(slash) = slash.filter(|slash| *slash > 0) else {
            return false;
        };
        self.in_test_directory(&path[..slash])
    }
    fn in_test_directory(&mut self, parent: &str) -> bool {
        if let Some(cached) = self.directories.get(parent) {
            return *cached;
        }
        let result = parent.split('/').any(|part| part != "." && holds_test_material(part));
        self.directories.insert(parent.to_string(), result);
        result
    }
}
fn push_escaped(out: &mut String, escaped: char) {
    match escaped {
        'n' => out.push('\n'),
        't' => out.push('\t'),
        'r' => out.push('\r'),
        '\\' | '\'' | '"' => out.push(escaped),
        '\n' => {}
        other => {
            out.push('\\');
            out.push(other);
        }
    }
}
fn unescape_python_string(content: &str) -> String {
    if !content.contains('\\') {
        return content.to_string();
    }
    let mut out = String::with_capacity(content.len());
    let mut chars = content.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        let Some(escaped) = chars.next() else {
            out.push('\\');
            break;
        };
        push_escaped(&mut out, escaped);
    }
    out
}
