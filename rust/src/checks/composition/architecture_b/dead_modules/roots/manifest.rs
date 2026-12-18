use std::collections::BTreeMap;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use super::super::super::common::{absolute_path, named_children};
use super::git::discover_manifest_entries;
use super::parse::{expand_script_targets, parse_pyproject, parse_script_manifest};
use super::{PYTHON_INIT, PathSet, Sources};
use crate::contract::{contract_relative, load_contract, matches_glob};
use crate::imports::paths::basename;
use crate::imports::python_statements::parse_python_ast;
use crate::imports::script_imports::targets::candidate_paths;
use crate::syntax::node_text;

static MAIN_GUARD: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"(?m)^if\s+__name__\s*==\s*['\"]__main__['\"]\s*:"#).ok());

fn contract_roots(paths: &[String], sources: &Sources, current: &str) -> PathSet {
    let start = paths
        .iter()
        .map(|path| absolute_path(current, path))
        .find(|path| Path::new(path).exists())
        .unwrap_or_else(|| current.to_string());
    let Ok(contract) = load_contract(Some(Path::new(&start))) else {
        return PathSet::new();
    };
    sources
        .keys()
        .filter(|path| {
            let absolute = absolute_path(current, path);
            let relative = contract_relative(&absolute, contract.root_dir.as_deref());
            contract
                .entrypoints
                .iter()
                .any(|pattern| matches_glob(&relative, pattern))
        })
        .cloned()
        .collect()
}

type Targets = BTreeMap<String, Vec<(String, String)>>;

fn matches_any(path: &str, targets: Option<&[(String, String)]>) -> bool {
    targets.is_some_and(|targets| {
        targets
            .iter()
            .any(|(exact, suffix)| path == exact || path.ends_with(suffix))
    })
}

fn targets_for<'a>(path: &str, files: &'a Targets, inits: &'a Targets) -> Option<&'a [(String, String)]> {
    let name = basename(path);
    if name != PYTHON_INIT {
        return files.get(name).map(Vec::as_slice);
    }
    let slash = path.rfind('/').filter(|slash| *slash > 0)?;
    let parent_start = path[..slash].rfind('/').map_or(0, |index| index + 1);
    inits.get(&path[parent_start..slash]).map(Vec::as_slice)
}

fn match_py_modules(sources: &Sources, modules: &PathSet) -> PathSet {
    let mut file_targets = Targets::new();
    let mut init_targets = Targets::new();
    for module in modules {
        let relative = module.replace('.', "/");
        let last = module.rsplit('.').next().unwrap_or(module);
        file_targets
            .entry(format!("{last}.py"))
            .or_default()
            .push((format!("{relative}.py"), format!("/{relative}.py")));
        init_targets.entry(last.to_string()).or_default().push((
            format!("{relative}/{PYTHON_INIT}"),
            format!("/{relative}/{PYTHON_INIT}"),
        ));
    }
    sources
        .keys()
        .filter(|path| path.ends_with(".py"))
        .filter(|path| matches_any(path, targets_for(path, &file_targets, &init_targets)))
        .cloned()
        .collect()
}

pub(crate) fn manifest_roots(paths: &[String], sources: &Sources, current: &str) -> PathSet {
    let mut python_modules = PathSet::new();
    let mut script_targets = Vec::new();
    for entry in discover_manifest_entries(paths, sources, current) {
        let Ok(text) = std::fs::read_to_string(&entry.path) else {
            continue;
        };
        let items = if entry.name == "pyproject.toml" {
            parse_pyproject(&text)
        } else {
            parse_script_manifest(&text, &entry.name)
        };
        if entry.name == "pyproject.toml" {
            python_modules.extend(items);
        } else {
            script_targets.extend(expand_script_targets(&items, &entry.relative_dir));
        }
    }
    let mut manifest = contract_roots(paths, sources, current);
    manifest.extend(match_py_modules(sources, &python_modules));
    manifest.extend(script_targets.iter().filter_map(|target| {
        candidate_paths(target)
            .into_iter()
            .find(|candidate| sources.contains_key(candidate))
    }));
    manifest
}

fn is_root_init(path: &str, sources: &Sources) -> bool {
    if basename(path) != PYTHON_INIT {
        return false;
    }
    let Some(slash) = path.rfind('/').filter(|slash| *slash != 0) else {
        return true;
    };
    let parent_init = match path[..slash].rfind('/') {
        Some(index) if index > 0 => format!("{}/{PYTHON_INIT}", &path[..index]),
        Some(0) => format!("/{PYTHON_INIT}"),
        _ => PYTHON_INIT.to_string(),
    };
    !sources.contains_key(&parent_init)
}

fn assignment_has_all(text: &str, statement: Node<'_>) -> bool {
    let Some(mut assignment) = (match statement.kind() {
        "assignment" => Some(statement),
        "expression_statement" => match named_children(statement).as_slice() {
            [assignment] if assignment.kind() == "assignment" => Some(*assignment),
            _ => None,
        },
        _ => None,
    }) else {
        return false;
    };
    loop {
        let all = assignment
            .child_by_field_name("left")
            .is_some_and(|left| left.kind() == "identifier" && node_text(text, left) == "__all__");
        if all {
            return true;
        }
        if assignment.child_by_field_name("type").is_some() {
            return false;
        }
        assignment = match assignment.child_by_field_name("right") {
            Some(right) if right.kind() == "assignment" => right,
            _ => return false,
        };
    }
}

fn defines_dunder_all(text: &str) -> bool {
    if !text.contains("__all__") {
        return false;
    }
    let Some(tree) = parse_python_ast(text) else {
        return false;
    };
    named_children(tree.root_node())
        .into_iter()
        .any(|statement| assignment_has_all(text, statement))
}

pub(crate) fn find_python_content_roots(candidates: &[String], sources: &Sources) -> PathSet {
    candidates
        .iter()
        .filter(|path| {
            let root_init = is_root_init(path, sources);
            let text = sources[*path].text();
            let has_main = text.starts_with("#!")
                || MAIN_GUARD
                    .as_ref()
                    .is_some_and(|pattern| text.contains("__main__") && pattern.is_match(text));
            has_main || (root_init && defines_dunder_all(text))
        })
        .cloned()
        .collect()
}
