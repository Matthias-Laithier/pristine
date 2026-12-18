mod sections;

use std::sync::Arc;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::common::{absolute_path, ends_with_ignore_ascii_case, production_text_at};
use super::CHECK_ID;
use crate::files::path_roles::{TEST_FILE_NAME, holds_test_material};
use crate::imports::paths::{basename, dirname};
use crate::imports::rust_imports::{RustImport, external_crates_in_imports, extract_rust_imports};
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::Outcome;
use crate::syntax::{Language, named_subtree, node_text, parse_tree};

const SKIPPED_FILE: &str = "build.rs";
const SKIPPED_DIRS: &[&str] = &["examples", "benches"];
type Cache = FxHashMap<String, Option<Arc<CargoDeps>>>;

const NAMED_ITEM_KINDS: &[&str] = &[
    "function_item",
    "struct_item",
    "enum_item",
    "trait_item",
    "type_item",
    "const_item",
    "static_item",
    "union_item",
    "macro_definition",
    "mod_item",
];

#[derive(Debug, Default)]
pub(super) struct CargoDeps {
    pub(super) own_crates: FxHashSet<String>,
    pub(super) runtime: FxHashSet<String>,
    pub(super) dev: FxHashSet<String>,
    pub(super) build: FxHashSet<String>,
    pub(super) unlisted_workspace: FxHashSet<String>,
}

impl CargoDeps {
    pub(super) fn finding_for(&self, name: &str) -> Option<(Severity, String)> {
        if self.unlisted_workspace.contains(name) {
            let message =
                format!("inherits '{name}' from a workspace that does not list it in [workspace.dependencies]");
            return Some((Severity::Error, message));
        }
        if self.runtime.contains(name) {
            return None;
        }
        if self.dev.contains(name) {
            let message =
                format!("production code imports dev dependency '{name}'; move it to [dependencies] or remove it");
            return Some((Severity::Error, message));
        }
        if self.build.contains(name) {
            let message =
                format!("production code imports build dependency '{name}'; move it to [dependencies] or remove it");
            return Some((Severity::Warning, message));
        }
        let message = format!("imports undeclared Rust crate '{name}' not listed in Cargo.toml");
        Some((Severity::Warning, message))
    }
}

fn is_rust_source(path: &str) -> bool {
    let name = basename(path);
    if name.len() <= 3
        || !ends_with_ignore_ascii_case(name, ".rs")
        || name == SKIPPED_FILE
        || TEST_FILE_NAME.is_match(name)
        || name.contains("fixture")
    {
        return false;
    }
    !dirname(path)
        .split('/')
        .any(|part| !part.is_empty() && (SKIPPED_DIRS.contains(&part) || holds_test_material(part)))
}

fn needs_deps(path: &str, outcomes: &FxHashMap<String, Outcome>) -> bool {
    !matches!(
        outcomes.get(path),
        Some(Outcome::Checked(checked)) if external_crates_in_imports(&checked.rust_imports).is_empty()
    )
}

fn scoped_names<'a>(tree: &tree_sitter::Tree, text: &'a str) -> (FxHashSet<&'a str>, FxHashSet<&'a str>) {
    let mut names = FxHashSet::default();
    let mut glob_roots = FxHashSet::default();
    for node in named_subtree(tree.root_node()) {
        if node.kind() == "use_wildcard"
            && let Some(path) = node.named_child(0)
        {
            glob_roots.insert(node_text(text, path).split("::").next().unwrap_or(""));
        }
        if NAMED_ITEM_KINDS.contains(&node.kind())
            && let Some(name) = node.child_by_field_name("name")
        {
            names.insert(node_text(text, name).trim_start_matches("r#"));
        }
    }
    (names, glob_roots)
}

fn imported_names(imports: &[RustImport]) -> FxHashSet<&str> {
    imports
        .iter()
        .filter(|import| !import.is_mod_decl)
        .filter_map(|import| import.path.rsplit_once("::").map(|(_, leaf)| leaf))
        .filter(|leaf| *leaf != "self")
        .collect()
}

fn file_findings(path: &str, text: &str, deps: &CargoDeps) -> Vec<Finding> {
    if !text.contains("use") {
        return Vec::new();
    }
    let Some(tree) = parse_tree(Language::Rust, text.as_bytes()) else {
        return Vec::new();
    };
    let imports: Vec<RustImport> = extract_rust_imports(text, &tree)
        .into_iter()
        .filter(|import| !import.in_test)
        .collect();
    let (mut local_names, glob_roots) = scoped_names(&tree, text);
    local_names.extend(imported_names(&imports));
    let mut seen = FxHashSet::default();
    let mut findings = Vec::new();
    for (line, name) in external_crates_in_imports(&imports) {
        if local_names.contains(name.as_str()) || deps.own_crates.contains(&name) || !seen.insert(name.clone()) {
            continue;
        }
        let Some((severity, message)) = deps.finding_for(&name) else {
            continue;
        };
        if !glob_roots.is_empty() && severity != Severity::Error {
            continue;
        }
        findings.push(Finding::code(path, line, CHECK_ID, severity, message));
    }
    findings
}

fn crates_clear(imports: &[RustImport], deps: &CargoDeps) -> bool {
    external_crates_in_imports(imports)
        .into_iter()
        .all(|(_, name)| deps.own_crates.contains(&name) || deps.finding_for(&name).is_none())
}

fn cached_clear(imports: &[RustImport], deps: &CargoDeps) -> bool {
    crates_clear(imports, deps)
        || imports.iter().any(|import| import.in_test) && {
            let runtime: Vec<RustImport> = imports.iter().filter(|import| !import.in_test).cloned().collect();
            crates_clear(&runtime, deps)
        }
}

fn findings(path: &str, deps: &CargoDeps, current: &str, outcomes: &FxHashMap<String, Outcome>) -> Vec<Finding> {
    let clear = matches!(
        outcomes.get(path),
        Some(Outcome::Checked(checked)) if cached_clear(&checked.rust_imports, deps)
    );
    if clear {
        Vec::new()
    } else {
        production_text_at(current, path).map_or_else(Vec::new, |text| file_findings(path, &text, deps))
    }
}

pub(super) fn check_at_with_outcomes(
    paths: &[String],
    current: &str,
    outcomes: &FxHashMap<String, Outcome>,
) -> Vec<Finding> {
    let mut cache = Cache::default();
    let mut seen: FxHashSet<&str> = FxHashSet::default();
    let work: Vec<(&str, Arc<CargoDeps>)> = paths
        .iter()
        .filter(|path| is_rust_source(path) && seen.insert(path.as_str()))
        .map(|path| (path.as_str(), dirname(path)))
        .filter(|(path, _)| needs_deps(path, outcomes))
        .filter_map(|(path, directory)| {
            let key = absolute_path(current, directory);
            let deps = cache
                .entry(key)
                .or_insert_with(|| sections::find_cargo_deps(directory, current))
                .clone()?;
            Some((path, deps))
        })
        .collect();
    work.par_iter()
        .flat_map_iter(|(path, deps)| findings(path, deps, current, outcomes).into_iter())
        .collect()
}
