use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};

use super::super::common::{absolute_path, is_test_str, named_children};
use crate::contract::{contract_relative, load_contract, matches_glob};
use crate::files::{IGNORED_DIRECTORY_NAMES, UNIGNORED_FILES, holds_test_material, ls_files};
use crate::imports::edges::SourceFile;
use crate::imports::paths::{basename, join, normpath};
use crate::imports::python_statements::parse_python_ast;
use crate::imports::repository::roots::{project_scope_root, repository_root};
use crate::imports::script_imports::targets::candidate_paths;
use crate::syntax::node_text;
use rustc_hash::FxHashMap;

const PYTHON_INIT: &str = "__init__.py";
const MANIFEST_NAMES: &[&str] = &["pyproject.toml", "package.json", "index.html"];
const BUILD_PREFIXES: &[&str] = &["dist/", "build/"];
const EXTERNAL_PREFIXES: &[&str] = &["http://", "https://", "//", "data:"];
const MAX_JSON_DEPTH: usize = 64;
const MAX_JSON_ITEMS: usize = 4096;
const ROOT_FILE_NAMES: &[&str] = &[
    "conftest.py",
    "__main__.py",
    "main.py",
    "app.py",
    "cli.py",
    "wsgi.py",
    "asgi.py",
    "index.tsx",
    "index.jsx",
    "main.tsx",
    "main.jsx",
    "main.ts",
    "main.js",
    "App.tsx",
    "App.jsx",
];
const NEXT_APP_STEMS: &[&str] = &[
    "page",
    "layout",
    "route",
    "loading",
    "error",
    "not-found",
    "template",
    "default",
    "global-error",
    "middleware",
    "instrumentation",
];
const NEXT_APP_SUFFIXES: &[&str] = &[".ts", ".tsx", ".js", ".jsx"];

static ROOT_DIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|/)(?:pages|routes|migrations|alembic|scripts)(?:/|$)").expect("valid root directory regex")
});
static MAIN_GUARD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?m)^if\s+__name__\s*==\s*['\"]__main__['\"]\s*:"#).expect("valid main guard regex")
});
static HTML_SCRIPT_SRC: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(r#"<script\b[^>]*\bsrc\s*=\s*["']([^"']+)["']"#)
        .case_insensitive(true)
        .build()
        .expect("valid HTML script regex")
});

fn table<'a>(value: Option<&'a toml::Value>, key: &str) -> Option<&'a toml::Table> {
    value
        .and_then(toml::Value::as_table)
        .and_then(|table| table.get(key))
        .and_then(toml::Value::as_table)
}

fn parse_pyproject(text: &str) -> Vec<String> {
    if !text.contains("scripts") && !text.contains("entry-points") {
        return Vec::new();
    }
    let Ok(document) = text.parse::<toml::Value>() else {
        return Vec::new();
    };
    let project = table(Some(&document), "project");
    let poetry = table(Some(&document), "tool")
        .and_then(|tool| tool.get("poetry"))
        .and_then(toml::Value::as_table);
    let mut tables: Vec<&toml::Table> = [
        project
            .and_then(|project| project.get("scripts"))
            .and_then(toml::Value::as_table),
        project
            .and_then(|project| project.get("gui-scripts"))
            .and_then(toml::Value::as_table),
        poetry
            .and_then(|poetry| poetry.get("scripts"))
            .and_then(toml::Value::as_table),
    ]
    .into_iter()
    .flatten()
    .collect();
    if let Some(entry_points) = project
        .and_then(|project| project.get("entry-points"))
        .and_then(toml::Value::as_table)
    {
        tables.extend(entry_points.values().filter_map(toml::Value::as_table));
    }
    let mut targets = BTreeSet::new();
    for table in tables {
        for value in table.values() {
            if let Some(target) = value.as_str().filter(|target| !target.trim().is_empty()) {
                targets.insert(target.split(':').next().unwrap_or("").trim().to_string());
            }
        }
    }
    targets.into_iter().collect()
}

fn collect_strings(value: &serde_json::Value) -> Vec<String> {
    let mut result = Vec::new();
    let mut stack = vec![(value, 0usize)];
    let mut visited = 0usize;
    while let Some((current, depth)) = stack.pop() {
        if visited >= MAX_JSON_ITEMS {
            break;
        }
        visited += 1;
        if let Some(text) = current.as_str() {
            result.push(text.to_string());
            continue;
        }
        if depth >= MAX_JSON_DEPTH {
            continue;
        }
        match current {
            serde_json::Value::Array(items) => {
                stack.extend(items.iter().rev().map(|item| (item, depth + 1)));
            }
            serde_json::Value::Object(items) => {
                stack.extend(items.values().rev().map(|item| (item, depth + 1)));
            }
            _ => {}
        }
    }
    result
}

fn parse_script_manifest(text: &str, name: &str) -> Vec<String> {
    if name != "package.json" {
        return if text.to_lowercase().contains("<script") {
            HTML_SCRIPT_SRC
                .captures_iter(text)
                .filter_map(|captures| captures.get(1))
                .map(|value| value.as_str().trim().to_string())
                .collect()
        } else {
            Vec::new()
        };
    }
    let Ok(package) = serde_json::from_str::<serde_json::Value>(text) else {
        return Vec::new();
    };
    let Some(package) = package.as_object() else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for key in ["main", "module", "bin", "exports"] {
        if let Some(value) = package.get(key) {
            items.extend(collect_strings(value));
        }
    }
    items
}

#[derive(Debug)]
struct ManifestEntry {
    path: PathBuf,
    name: String,
    relative_dir: String,
}

fn relative_to(resolved: &str, current: &str) -> String {
    if resolved == current {
        return ".".to_string();
    }
    let prefix = format!("{}/", current.trim_end_matches('/'));
    resolved.strip_prefix(&prefix).unwrap_or(resolved).to_string()
}

fn collect_ancestors(
    paths: &[String],
    sources: &FxHashMap<String, SourceFile>,
) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut relative = BTreeSet::from([String::new()]);
    let mut external = BTreeSet::new();
    for path in paths.iter().chain(sources.keys()) {
        let slash = path.rfind('/');
        if slash.is_none_or(|index| index == 0) {
            if slash == Some(0) {
                external.insert("/".to_string());
            }
            continue;
        }
        let mut current = path[..slash.unwrap_or(0)].to_string();
        if current.starts_with('/') || current.split('/').any(|part| part == "..") {
            external.insert(current);
            continue;
        }
        while !current.is_empty() && !relative.contains(&current) {
            relative.insert(current.clone());
            current = current
                .rfind('/')
                .filter(|index| *index > 0)
                .map_or(String::new(), |index| current[..index].to_string());
        }
    }
    (relative, external)
}

fn walk_ancestors(start: &Path, stop: &Path, current: &str, found: &mut BTreeMap<PathBuf, String>) {
    let mut current_path = start.to_path_buf();
    while !found.contains_key(&current_path) {
        let text = current_path.to_string_lossy().into_owned();
        let relative = relative_to(&text, current);
        found.insert(
            current_path.clone(),
            if relative == "." { String::new() } else { relative },
        );
        let parent = current_path.parent().map(Path::to_path_buf);
        if current_path == stop
            || parent.as_ref().is_none_or(|parent| parent == &current_path)
            || !current_path.starts_with(stop)
        {
            break;
        }
        let Some(parent) = parent else {
            break;
        };
        current_path = parent;
    }
}

fn git_manifest_entries(
    repo_root: &Path,
    current: &str,
    current_path: &Path,
    relative_dirs: &BTreeSet<String>,
    above: &BTreeMap<PathBuf, String>,
) -> Option<Vec<ManifestEntry>> {
    let raw_files = ls_files(repo_root, &UNIGNORED_FILES)?;
    if raw_files.is_empty() {
        return None;
    }
    let listed = repo_root.to_string_lossy().into_owned();
    let resolved_root = std::fs::canonicalize(repo_root)
        .unwrap_or_else(|_| repo_root.to_path_buf())
        .to_string_lossy()
        .into_owned();
    let same_root = resolved_root == current;
    let prefix = format!("{}/", current.trim_end_matches('/'));
    let use_relative = same_root && listed == current;
    let mut entries = Vec::new();
    for raw in raw_files {
        let name = basename(&raw);
        if !MANIFEST_NAMES.contains(&name) {
            continue;
        }
        if let Some((parent, _)) = raw.rsplit_once('/')
            && parent.split('/').any(|part| IGNORED_DIRECTORY_NAMES.contains(part))
        {
            continue;
        }
        let probe = if use_relative {
            raw.clone()
        } else {
            format!("{listed}/{raw}")
        };
        if !Path::new(&probe).is_file() {
            continue;
        }
        let manifest = if same_root {
            raw.clone()
        } else {
            let resolved = format!("{resolved_root}/{raw}");
            if resolved == current {
                ".".to_string()
            } else {
                resolved.strip_prefix(&prefix).unwrap_or(&resolved).to_string()
            }
        };
        let directory = match manifest.rfind('/') {
            None => "",
            Some(0) => "/",
            Some(index) => &manifest[..index],
        };
        if relative_dirs.contains(directory) {
            entries.push(ManifestEntry {
                path: current_path.join(&manifest),
                name: name.to_string(),
                relative_dir: directory.to_string(),
            });
        } else if directory.starts_with('/')
            && let Some(relative) = above.get(Path::new(directory))
        {
            entries.push(ManifestEntry {
                path: PathBuf::from(&manifest),
                name: name.to_string(),
                relative_dir: relative.clone(),
            });
        }
    }
    Some(entries)
}

fn discover_manifest_entries(
    paths: &[String],
    sources: &FxHashMap<String, SourceFile>,
    current: &str,
) -> Vec<ManifestEntry> {
    let current_path = PathBuf::from(current);
    let (relative_dirs, external_dirs) = collect_ancestors(paths, sources);
    let repo_root = repository_root(&current_path);
    let scope = project_scope_root(&current_path).or_else(|| repo_root.clone());
    let stop = scope
        .as_ref()
        .and_then(|path| std::fs::canonicalize(path).ok())
        .unwrap_or_else(|| current_path.clone());
    let mut above = BTreeMap::new();
    walk_ancestors(&current_path, &stop, current, &mut above);
    if let Some(repo_root) = repo_root.as_ref()
        && external_dirs.is_empty()
        && let Some(entries) = git_manifest_entries(repo_root, current, &current_path, &relative_dirs, &above)
    {
        return entries;
    }
    for external in &external_dirs {
        let start = PathBuf::from(crate::imports::edges::realpath(external));
        let scope = project_scope_root(&start)
            .or_else(|| repository_root(&start))
            .and_then(|path| std::fs::canonicalize(path).ok())
            .unwrap_or_else(|| current_path.clone());
        walk_ancestors(&start, &scope, current, &mut above);
    }
    for relative in &relative_dirs {
        let directory = if relative.is_empty() {
            current_path.clone()
        } else {
            current_path.join(relative)
        };
        above.entry(directory).or_insert_with(|| relative.clone());
    }
    let mut entries = Vec::new();
    for (directory, relative) in above {
        for name in MANIFEST_NAMES {
            entries.push(ManifestEntry {
                path: directory.join(name),
                name: (*name).to_string(),
                relative_dir: relative.clone(),
            });
        }
    }
    entries
}

fn expand_script_targets(raw_targets: &[String], relative_dir: &str) -> Vec<String> {
    let mut output = Vec::new();
    for target in raw_targets {
        if target.is_empty() || EXTERNAL_PREFIXES.iter().any(|prefix| target.starts_with(prefix)) {
            continue;
        }
        let without_query = target.split('?').next().unwrap_or("");
        let without_fragment = without_query.split('#').next().unwrap_or("");
        let cleaned = normpath(without_fragment.trim_start_matches('/'));
        let mut variants = vec![cleaned.clone()];
        for prefix in BUILD_PREFIXES {
            if let Some(stripped) = cleaned.strip_prefix(prefix) {
                variants.push(format!("src/{stripped}"));
            }
        }
        for variant in variants {
            output.push(normpath(&join(relative_dir, &variant)));
        }
    }
    output
}

fn matches_any(path: &str, targets: Option<&Vec<(String, String)>>) -> bool {
    targets.is_some_and(|targets| {
        targets
            .iter()
            .any(|(exact, suffix)| path == exact || path.ends_with(suffix))
    })
}

fn match_py_modules(sources: &FxHashMap<String, SourceFile>, modules: &BTreeSet<String>) -> BTreeSet<String> {
    let mut file_targets: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut init_targets: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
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
    let mut matched = BTreeSet::new();
    for path in sources.keys() {
        if !path.ends_with(".py") {
            continue;
        }
        let slash = path.rfind('/');
        let name = basename(path);
        let targets = if name == PYTHON_INIT {
            slash.filter(|slash| *slash > 0).and_then(|slash| {
                let parent_start = path[..slash].rfind('/').map_or(0, |index| index + 1);
                init_targets.get(&path[parent_start..slash])
            })
        } else {
            file_targets.get(name)
        };
        if matches_any(path, targets) {
            matched.insert(path.clone());
        }
    }
    matched
}

fn contract_roots(paths: &[String], sources: &FxHashMap<String, SourceFile>, current: &str) -> BTreeSet<String> {
    let start = paths
        .iter()
        .map(|path| absolute_path(current, path))
        .find(|path| Path::new(path).exists())
        .unwrap_or_else(|| current.to_string());
    let Ok(contract) = load_contract(Some(Path::new(&start))) else {
        return BTreeSet::new();
    };
    if contract.entrypoints.is_empty() {
        return BTreeSet::new();
    }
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

fn manifest_roots(paths: &[String], sources: &FxHashMap<String, SourceFile>, current: &str) -> BTreeSet<String> {
    let known: BTreeSet<String> = sources.keys().cloned().collect();
    let mut python_modules = BTreeSet::new();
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
        if items.is_empty() {
            continue;
        }
        if entry.name == "pyproject.toml" {
            python_modules.extend(items);
        } else {
            script_targets.extend(expand_script_targets(&items, &entry.relative_dir));
        }
    }
    let mut manifest = contract_roots(paths, sources, current);
    manifest.extend(match_py_modules(sources, &python_modules));
    for target in script_targets {
        if let Some(found) = candidate_paths(&target)
            .into_iter()
            .find(|candidate| known.contains(candidate))
        {
            manifest.insert(found);
        }
    }
    manifest
}

fn is_test_dir(parent: &str) -> bool {
    parent.split('/').any(|part| part != "." && holds_test_material(part))
}

fn is_path_root(path: &str) -> Option<bool> {
    let slash = path.rfind('/');
    let name = basename(path);
    let parent = slash.filter(|index| *index > 0).map_or("", |index| &path[..index]);
    if name == "conftest.py" {
        return (parent.is_empty() || !is_test_dir(parent)).then_some(true);
    }
    let (stem, extension) = name
        .rfind('.')
        .map_or(("", name), |index| (&name[..index], &name[index + 1..]));
    let named_root = ROOT_FILE_NAMES.contains(&name)
        || (NEXT_APP_STEMS.contains(&stem) && NEXT_APP_SUFFIXES.contains(&format!(".{extension}").as_str()))
        || (!extension.is_empty() && stem.contains('.') && name.to_lowercase().contains(".config."))
        || ROOT_DIR.is_match(&parent.to_lowercase());
    if (named_root || path.ends_with(".py")) && !is_test_str(path) {
        Some(named_root)
    } else {
        None
    }
}

fn root_init(path: &str, sources: &FxHashMap<String, SourceFile>) -> (bool, bool) {
    let slash = path.rfind('/');
    if basename(path) != PYTHON_INIT {
        return (false, false);
    }
    if slash.is_none_or(|index| index == 0) {
        return (true, false);
    }
    let slash = slash.unwrap_or(0);
    let grandparent = path[..slash].rfind('/').map_or(-1, |index| index as isize);
    let parent_init = if grandparent > 0 {
        format!("{}/{PYTHON_INIT}", &path[..grandparent as usize])
    } else if grandparent == 0 {
        format!("/{PYTHON_INIT}")
    } else {
        PYTHON_INIT.to_string()
    };
    (true, !sources.contains_key(&parent_init))
}

fn assignment_has_all(text: &str, statement: tree_sitter::Node<'_>) -> bool {
    let mut assignment = if statement.kind() == "assignment" {
        statement
    } else {
        let mut children = named_children(statement);
        if statement.kind() != "expression_statement" || children.len() != 1 {
            return false;
        }
        let Some(assignment) = children.pop() else {
            return false;
        };
        if assignment.kind() != "assignment" {
            return false;
        }
        assignment
    };
    loop {
        if assignment
            .child_by_field_name("left")
            .is_some_and(|left| left.kind() == "identifier" && node_text(text, left) == "__all__")
        {
            return true;
        }
        if assignment.child_by_field_name("type").is_some() {
            return false;
        }
        let Some(right) = assignment.child_by_field_name("right") else {
            return false;
        };
        if right.kind() != "assignment" {
            return false;
        }
        assignment = right;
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

fn is_python_content_root(path: &str, sources: &FxHashMap<String, SourceFile>) -> bool {
    let (_, is_root_init) = root_init(path, sources);
    let text = sources[path].text();
    let has_main = text.starts_with("#!") || (text.contains("__main__") && MAIN_GUARD.is_match(text));
    has_main || (is_root_init && defines_dunder_all(text))
}

pub(super) fn discover_fast_roots(
    paths: &[String],
    sources: &FxHashMap<String, SourceFile>,
    has_edges: bool,
    current: &str,
) -> (BTreeSet<String>, Vec<String>) {
    let manifest = manifest_roots(paths, sources, current);
    if !has_edges && manifest.is_empty() {
        return (BTreeSet::new(), Vec::new());
    }
    let mut roots = manifest;
    let mut python_candidates = Vec::new();
    let mut source_paths: Vec<&String> = sources.keys().collect();
    source_paths.sort_unstable();
    for path in source_paths {
        if roots.contains(path) {
            continue;
        }
        match is_path_root(path) {
            Some(true) => {
                roots.insert(path.clone());
            }
            Some(false) => python_candidates.push(path.clone()),
            None => {}
        }
    }
    (roots, python_candidates)
}

pub(super) fn find_python_content_roots(
    candidates: &[String],
    sources: &FxHashMap<String, SourceFile>,
) -> BTreeSet<String> {
    candidates
        .iter()
        .filter(|path| is_python_content_root(path, sources))
        .cloned()
        .collect()
}
