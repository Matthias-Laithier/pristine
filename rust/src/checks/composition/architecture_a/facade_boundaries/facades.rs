use super::super::common::{field_children, import_name, path_name, python_string_value};
use super::definition::{
    Facade, FacadeKey, FacadeKind, PYTHON_INIT, Potential, Resolved, SCRIPT_EXPORT, SCRIPT_LINE_EXPORT, SCRIPT_NOISE,
    Sources, dir_of, stem_of,
};
use super::rust_facades::{rust_facade_exports, uses_rust_facade};
use crate::imports::edges::ImportEdge;
use crate::imports::python_statements::{PythonImport, parse_python_ast, python_imports};
use crate::syntax::{named_children, node_text};
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;
pub struct FacadeContext<'a> {
    pub potential: Potential,
    resolved: Resolved,
    sources: &'a Sources,
    imports: FxHashMap<String, Vec<PythonImport>>,
}
fn script_facade(text: &str) -> bool {
    if !text.contains("export") {
        return false;
    }
    if !text.contains("/*")
        && !text.contains('`')
        && SCRIPT_LINE_EXPORT.as_ref().is_some_and(|regex| regex.is_match(text))
    {
        return true;
    }
    let (Some(noise), Some(export)) = (SCRIPT_NOISE.as_ref(), SCRIPT_EXPORT.as_ref()) else {
        return false;
    };
    export.is_match(&noise.replace_all(text, " "))
}
fn facade_child(target: &str, facade_dir: &str) -> String {
    let target_dir = dir_of(target);
    let target_name = path_name(target);
    let stem = stem_of(target_name);
    if target_dir == facade_dir {
        return stem.to_string();
    }
    if target_name == PYTHON_INIT && dir_of(&target_dir) == facade_dir {
        return path_name(&target_dir).to_string();
    }
    String::new()
}
fn from_import_names(text: &str, statement: Node<'_>, package: &str, imported: &mut Vec<String>) {
    let raw_module = statement
        .child_by_field_name("module_name")
        .map(|module| node_text(text, module))
        .unwrap_or("");
    let level = raw_module.bytes().take_while(|byte| *byte == b'.').count();
    let module = raw_module.trim_start_matches('.');
    let relative_or_package =
        level == 1 || (level == 0 && !module.is_empty() && module.split('.').any(|part| part == package));
    if !relative_or_package {
        return;
    }
    for name in field_children(statement, "name") {
        if let Some((local, _)) = import_name(text, name) {
            imported.push(local.to_string());
        }
    }
}
fn targets_all(text: &str, assignment: Node<'_>) -> bool {
    let Some(left) = assignment.child_by_field_name("left") else {
        return false;
    };
    match left.kind() {
        "identifier" => node_text(text, left) == "__all__",
        "pattern_list" | "tuple_pattern" | "expression_list" => named_children(left)
            .iter()
            .any(|target| target.kind() == "identifier" && node_text(text, *target) == "__all__"),
        _ => false,
    }
}
fn all_literal<'a>(text: &str, statement: Node<'a>) -> Option<Node<'a>> {
    if statement.kind() != "expression_statement" {
        return None;
    }
    let assignment = *named_children(statement).first()?;
    if assignment.kind() != "assignment" || !targets_all(text, assignment) {
        return None;
    }
    let right = assignment.child_by_field_name("right")?;
    matches!(right.kind(), "list" | "tuple").then_some(right)
}
fn collect_exports(text: &str, right: Node<'_>, exports: &mut FxHashSet<String>) {
    for element in named_children(right) {
        if element.kind() == "string"
            && let Some(value) = python_string_value(text, element)
        {
            exports.insert(value);
        }
    }
}
fn python_exports(text: &str, package: &str) -> FxHashSet<String> {
    if !text.contains("__all__") {
        return FxHashSet::default();
    }
    let Some(tree) = parse_python_ast(text) else {
        return FxHashSet::default();
    };
    let mut exports: FxHashSet<String> = FxHashSet::default();
    let mut imported: Vec<String> = Vec::new();
    for statement in named_children(tree.root_node()) {
        if statement.kind() == "import_from_statement" {
            from_import_names(text, statement, package, &mut imported);
            continue;
        }
        if let Some(right) = all_literal(text, statement) {
            collect_exports(text, right, &mut exports);
        }
    }
    let ok = !exports.is_empty() && imported.iter().any(|local| exports.contains(local));
    if ok { exports } else { FxHashSet::default() }
}
impl<'a> FacadeContext<'a> {
    pub fn new(potential: Potential, sources: &'a Sources) -> Self {
        FacadeContext {
            potential,
            resolved: FxHashMap::default(),
            sources,
            imports: FxHashMap::default(),
        }
    }
    fn facade_of(&self, path: &str, directory: &str, kind: FacadeKind) -> Option<Facade> {
        let source = self.sources.get(path)?;
        let text = source.text();
        match kind {
            FacadeKind::Python => {
                let exports = python_exports(text, path_name(directory));
                (!exports.is_empty()).then(|| (path.to_string(), exports))
            }
            FacadeKind::Script => script_facade(text).then(|| (path.to_string(), FxHashSet::default())),
            FacadeKind::Rust => rust_facade_exports(text).map(|exports| (path.to_string(), exports)),
        }
    }
    pub fn resolve(&mut self, key: &FacadeKey) -> Option<Facade> {
        if let Some(cached) = self.resolved.get(key) {
            return cached.clone();
        }
        let (directory, kind) = key;
        let mut candidates = self.potential.get(key).cloned().unwrap_or_default();
        if candidates.len() > 1 {
            candidates.sort();
        }
        let found = candidates
            .iter()
            .rev()
            .find_map(|path| self.facade_of(path, directory, *kind));
        self.resolved.insert(key.clone(), found.clone());
        found
    }
    pub fn uses_rust(&self, edge: &ImportEdge, facade_dir: &str, exports: &FxHashSet<String>) -> bool {
        if !edge.source.ends_with(".rs") || exports.is_empty() {
            return false;
        }
        self.sources
            .get(&edge.source)
            .is_some_and(|source| uses_rust_facade(source, edge, facade_dir, exports))
    }

    pub fn uses_python(&mut self, edge: &ImportEdge, facade_dir: &str, exports: &FxHashSet<String>) -> bool {
        if !edge.source.ends_with(".py") || exports.is_empty() {
            return false;
        }
        let child = facade_child(&edge.target, facade_dir);
        if child.is_empty() || !exports.contains(&child) {
            return false;
        }
        let Some(source) = self.sources.get(&edge.source) else {
            return false;
        };
        let imports = self
            .imports
            .entry(edge.source.clone())
            .or_insert_with(|| python_imports(source.text()));
        let package = path_name(facade_dir);
        let suffix = format!(".{package}");
        imports.iter().any(|statement| {
            statement.line == edge.line
                && statement.names.iter().any(|name| name == &child)
                && (statement.module == package || statement.module.ends_with(&suffix))
        })
    }
}
