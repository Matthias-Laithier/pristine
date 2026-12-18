pub use super::super::common::{Outcomes, Sources, qualify};
use super::super::common::{dotted_name, import_name_pairs, python_module_prefix};
use crate::files::path_roles::{PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material};
use crate::imports::paths::split;
use crate::reports::outcomes::Outcome;
use crate::syntax::named_children;
use crate::syntax::node_text;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_calls::import_bindings_in;
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use tree_sitter::Node;
pub type Facts = Vec<(String, usize)>;
pub const PACKED_LINE: usize = usize::MAX;
const EXEMPT_DIRS: &[&str] = &["tests", "migrations", "alembic", "scripts"];
pub fn is_skipped(outcomes: &Outcomes, path: &str) -> bool {
    matches!(
        outcomes.get(path),
        Some(Outcome::Skipped(_) | Outcome::Unchecked(_) | Outcome::Unsupported(_))
    )
}
pub fn outcome_facts(outcomes: &Outcomes, path: &str) -> Option<Facts> {
    match outcomes.get(path) {
        Some(Outcome::Checked(outcome)) => outcome.singleton_facts.clone(),
        _ => None,
    }
}
pub fn upsert_min(rows: &mut Facts, key: String, line: usize) {
    match rows.iter_mut().find(|(existing, _)| *existing == key) {
        Some((_, existing_line)) => *existing_line = (*existing_line).min(line),
        None => rows.push((key, line)),
    }
}
pub fn is_exempt_directory(directory: &str, exempt_dirs: &[&str]) -> bool {
    directory
        .split('/')
        .any(|part| exempt_dirs.contains(&part.to_lowercase().as_str()) || holds_test_material(part))
}
pub fn nfkc_ascii(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\u{FF01}'..='\u{FF5E}' => {
                out.push(char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch));
            }
            _ => out.push(ch),
        }
    }
    Cow::Owned(out)
}
pub fn is_eligible(path: &str) -> bool {
    let (directory, name) = split(path);
    name.ends_with(".py")
        && name != PYTEST_CONFTEST
        && name != "__main__.py"
        && !is_exempt_directory(directory, EXEMPT_DIRS)
        && !TEST_FILE_NAME.is_match(name)
}
fn record_from_import(
    text: &str,
    node: Node<'_>,
    bindings: &mut FxHashMap<String, String>,
    imported: &mut FxHashMap<String, String>,
) {
    let prefix = if node.kind() == "future_import_statement" {
        python_module_prefix(text, node)
    } else {
        String::new()
    };
    for (local, original) in import_name_pairs(text, node) {
        imported.insert(local.to_string(), original.to_string());
        if !prefix.is_empty() {
            bindings.insert(local.to_string(), format!("{prefix}{original}"));
        }
    }
}
pub struct Bindings<'a> {
    pub bindings: FxHashMap<String, String>,
    pub imported: FxHashMap<String, String>,
    pub classes: Vec<Node<'a>>,
}
pub fn collect_bindings<'a>(text: &str, root: Node<'a>) -> Bindings<'a> {
    let mut bindings: FxHashMap<String, String> = import_bindings_in(text, root).into_iter().collect();
    bindings.retain(|local, _| local != "*");
    let mut imported = FxHashMap::default();
    let mut classes = Vec::new();
    for node in subtree_nodes(root) {
        match node.kind() {
            "import_from_statement" | "future_import_statement" => {
                record_from_import(text, node, &mut bindings, &mut imported);
            }
            "class_definition" => classes.push(node),
            _ => {}
        }
    }
    Bindings {
        bindings,
        imported,
        classes,
    }
}
pub fn local_class_names<'a>(text: &'a str, classes: &[Node<'_>]) -> FxHashSet<&'a str> {
    classes
        .iter()
        .filter_map(|class| class.child_by_field_name("name"))
        .map(|name| node_text(text, name))
        .collect()
}
fn record_base(facts: &mut Facts, bindings: &Bindings<'_>, name: &str, base: &str, local: &FxHashSet<&str>) {
    if qualify(base, &bindings.bindings).as_deref() == Some("pydantic_settings.BaseSettings") {
        facts.push((format!("D:{name}"), 0));
    }
    if local.contains(base) {
        facts.push((format!("L:{name}:{base}"), 0));
        return;
    }
    let tail = base.rsplit('.').next().unwrap_or(base);
    facts.push((format!("E:{name}:{tail}"), 0));
    if let Some(original) = bindings.imported.get(base) {
        facts.push((format!("E:{name}:{original}"), 0));
    }
}
fn class_fact(text: &str, class: Node<'_>, bindings: &Bindings<'_>, local: &FxHashSet<&str>) -> Facts {
    let mut facts = Vec::new();
    let Some(name) = class.child_by_field_name("name") else {
        return facts;
    };
    let Some(superclasses) = class.child_by_field_name("superclasses") else {
        return facts;
    };
    let name = node_text(text, name);
    for base_node in named_children(superclasses) {
        let Some(base) = dotted_name(text, base_node) else {
            continue;
        };
        record_base(&mut facts, bindings, name, &base, local);
    }
    facts
}
pub fn class_facts(text: &str, bindings: &Bindings<'_>) -> Facts {
    let local = local_class_names(text, &bindings.classes);
    bindings
        .classes
        .iter()
        .flat_map(|class| class_fact(text, *class, bindings, &local))
        .collect()
}
