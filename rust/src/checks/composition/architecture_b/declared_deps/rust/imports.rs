use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};

use super::super::super::common::{absolute_path, ends_with_ignore_ascii_case, production_text_at};
use super::super::CHECK_ID;
use super::CargoDeps;
use super::macro_modules;
use crate::files::path_roles::{TEST_FILE_NAME, holds_test_material};
use crate::imports::paths::{basename, dirname};
use crate::imports::rust_imports::{RustImport, external_crates_in_imports, extract_rust_imports};
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::Outcome;
use crate::syntax::{Language, named_subtree, node_text, parse_tree};

const SKIPPED_FILE: &str = "build.rs";
const SKIPPED_DIRS: &[&str] = &[
    "examples",
    "benches",
    "test_helpers",
    "test_util",
    "test_utils",
    "testing",
];
const SKIPPED_FILES: &[&str] = &[
    "test.rs",
    "testutil.rs",
    "test_util.rs",
    "test_utils.rs",
    "test_helpers.rs",
    "testing.rs",
    "mocks.rs",
    "mocked.rs",
];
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

pub(super) fn is_rust_source(path: &str) -> bool {
    let name = basename(path);
    if name.len() <= 3
        || !ends_with_ignore_ascii_case(name, ".rs")
        || name == SKIPPED_FILE
        || SKIPPED_FILES.contains(&name)
        || name.starts_with("mock_")
        || TEST_FILE_NAME.is_match(name)
        || name.contains("fixture")
    {
        return false;
    }
    !dirname(path)
        .split('/')
        .any(|part| !part.is_empty() && (SKIPPED_DIRS.contains(&part) || holds_test_material(part)))
}

pub(super) fn needs_deps(path: &str, outcomes: &FxHashMap<String, Outcome>) -> bool {
    !matches!(
        outcomes.get(path),
        Some(Outcome::Checked(checked)) if external_crates_in_imports(&checked.rust_imports).is_empty()
    )
}

fn scoped_names<'a>(
    tree: &tree_sitter::Tree,
    text: &'a str,
    imports: &'a [RustImport],
) -> (FxHashSet<&'a str>, FxHashSet<&'a str>) {
    let mut names = FxHashSet::default();
    let mut glob_roots = FxHashSet::default();
    for node in named_subtree(tree.root_node()) {
        if node.kind() == "use_wildcard"
            && let Some(path) = node.named_child(0)
        {
            glob_roots.insert(node_text(text, path).split("::").next().unwrap_or(""));
        }
        if node.kind() == "use_as_clause"
            && let Some(alias) = node.child_by_field_name("alias")
        {
            names.insert(node_text(text, alias).trim_start_matches("r#"));
        }
        if NAMED_ITEM_KINDS.contains(&node.kind())
            && let Some(name) = node.child_by_field_name("name")
        {
            names.insert(node_text(text, name).trim_start_matches("r#"));
        }
    }
    names.extend(macro_modules::names(tree, text));
    names.extend(imported_names(imports));
    (names, glob_roots)
}

fn imported_names(imports: &[RustImport]) -> FxHashSet<&str> {
    imports
        .iter()
        .filter(|import| !import.is_mod_decl)
        .filter_map(|import| {
            let path = import.path.strip_suffix("::self").unwrap_or(&import.path);
            path.rsplit_once("::").map(|(_, leaf)| leaf)
        })
        .collect()
}

fn sibling_module(directory: &str, name: &str) -> bool {
    let directory = Path::new(directory);
    directory.join(format!("{name}.rs")).is_file() || directory.join(name).is_dir()
}

fn production_imports(text: &str, tree: &tree_sitter::Tree) -> Vec<RustImport> {
    extract_rust_imports(text, tree)
        .into_iter()
        .filter(|import| !import.in_test)
        .collect()
}

fn file_findings(path: &str, current: &str, text: &str, deps: &CargoDeps) -> Vec<Finding> {
    if !text.contains("use") {
        return Vec::new();
    }
    let Some(tree) = parse_tree(Language::Rust, text.as_bytes()) else {
        return Vec::new();
    };
    let imports = production_imports(text, &tree);
    let (local_names, glob_roots) = scoped_names(&tree, text, &imports);
    let directory = absolute_path(current, dirname(path));
    let mut seen = FxHashSet::default();
    let mut findings = Vec::new();
    for (line, name) in external_crates_in_imports(&imports) {
        if !seen.insert(name.clone())
            || local_names.contains(name.as_str())
            || sibling_module(&directory, &name)
            || deps.own_crates.contains(&name)
        {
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

pub(super) fn findings(
    path: &str,
    deps: &CargoDeps,
    current: &str,
    outcomes: &FxHashMap<String, Outcome>,
) -> Vec<Finding> {
    let clear = matches!(
        outcomes.get(path),
        Some(Outcome::Checked(checked)) if cached_clear(&checked.rust_imports, deps)
    );
    if clear {
        Vec::new()
    } else {
        production_text_at(current, path).map_or_else(Vec::new, |text| file_findings(path, current, &text, deps))
    }
}
