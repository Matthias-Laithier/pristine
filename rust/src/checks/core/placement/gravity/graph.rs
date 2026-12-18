use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::core::placement::common::{
    absolute_path, base_name, directory_of, disk_path, is_test_directory, is_test_name,
};
use crate::contract::{Contract, contract_relative, load_contract, matches_glob};
use crate::files::paths::is_ancestor;
use crate::imports::barrels::{PACKAGE_INIT, SCRIPT_INDEX_NAMES, is_pure_barrel_source};
use crate::imports::edges::{ImportEdge, SourceFile};

pub(super) type Adjacency<'a> = FxHashMap<&'a str, Vec<&'a str>>;
pub(super) type Nodes<'a> = FxHashSet<&'a str>;

const SERVICES_DIRECTORY: &str = "services";
const SHARED_FOLDER_NAMES: &[&str] = &["shared", "common", "core", "lib", "types", "schemas", "hooks"];
const ROOT_DIRS: &[&str] = &[".", "src", "app", "packages", "apps"];
const ENTRYPOINT_DIR_NAMES: &[&str] = &["cli", "cmd", "bin", "entrypoints"];
const COMPOSITION_ROOTS: &str = "main.py main.rs app.py cli.py registry.py registry.rs mod.rs lib.rs App.tsx index.tsx __main__.py routes.py router.ts router.tsx";

pub(super) struct Classes<'a> {
    pub(super) barrels: Nodes<'a>,
    pub(super) test_paths: Nodes<'a>,
}

impl<'a> Classes<'a> {
    pub(super) fn new(sources: &'a FxHashMap<String, SourceFile>) -> Self {
        let barrels = sources
            .iter()
            .filter(|(_, source)| is_pure_barrel_source(source))
            .map(|(path, _)| path.as_str())
            .collect();
        let test_paths = sources
            .keys()
            .filter(|path| is_test_name(base_name(path)) || is_test_directory(directory_of(path)))
            .map(String::as_str)
            .collect();
        Self { barrels, test_paths }
    }
}

pub(super) fn build_adjacency<'a>(
    edges: impl IntoIterator<Item = &'a ImportEdge>,
    test_paths: &Nodes<'a>,
) -> (Adjacency<'a>, Adjacency<'a>) {
    let mut incoming = Adjacency::default();
    let mut outgoing = Adjacency::default();
    for edge in edges {
        if edge.source == edge.target
            || test_paths.contains(edge.source.as_str())
            || test_paths.contains(edge.target.as_str())
        {
            continue;
        }
        incoming
            .entry(edge.target.as_str())
            .or_default()
            .push(edge.source.as_str());
        outgoing
            .entry(edge.source.as_str())
            .or_default()
            .push(edge.target.as_str());
    }
    (incoming, outgoing)
}

pub(super) fn production_importers<'a>(target: &'a str, incoming: &Adjacency<'a>, barrels: &Nodes<'a>) -> Vec<&'a str> {
    let mut visited: Nodes<'a> = [target].into_iter().collect();
    let mut pending: Vec<&'a str> = incoming.get(target).into_iter().flatten().copied().collect();
    let mut output = Vec::new();
    while let Some(current) = pending.pop() {
        if !visited.insert(current) {
            continue;
        }
        if barrels.contains(current) {
            pending.extend(incoming.get(current).into_iter().flatten().copied());
        } else {
            output.push(current);
        }
    }
    output
}

pub(super) fn unique_paths<'a>(paths: &'a [String], sources: &FxHashMap<String, SourceFile>) -> Vec<&'a str> {
    let mut unique: Vec<&str> = paths
        .iter()
        .map(String::as_str)
        .filter(|path| sources.contains_key(*path))
        .collect();
    unique.sort_unstable();
    unique.dedup();
    unique
}

pub(super) fn load_optional_contract(paths: &[String], base: &str) -> Option<Contract> {
    let anchor = paths
        .iter()
        .map(|path| disk_path(base, path))
        .find(|path| path.exists())
        .unwrap_or_else(|| disk_path(base, "."));
    load_contract(Some(&anchor)).ok()
}

fn matches_service_entry(absolute: &str, entry: &str, parts: &[&str], contract: &Contract) -> bool {
    let cleaned = entry.trim().trim_matches('/');
    if cleaned.is_empty() {
        return false;
    }
    if !cleaned.contains('/') && !cleaned.contains('*') {
        return parts.contains(&cleaned);
    }
    matches_glob(&contract_relative(absolute, contract.root_dir.as_deref()), cleaned)
}

pub(super) fn in_service_dir(base: &str, path: &str, file_dir: &str, contract: Option<&Contract>) -> bool {
    let parts: Vec<&str> = file_dir
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.contains(&SERVICES_DIRECTORY) {
        return true;
    }
    let Some(contract) = contract.filter(|contract| !contract.service_dirs.is_empty()) else {
        return false;
    };
    let absolute = absolute_path(base, path);
    contract
        .service_dirs
        .iter()
        .any(|entry| matches_service_entry(&absolute, entry, &parts, contract))
}

pub(super) fn single_foreign_consumer<'a>(file_dir: &str, importers: &[&'a str]) -> Option<&'a str> {
    let first = *importers.first()?;
    let consumer_dir = directory_of(first);
    let blocked = ROOT_DIRS.contains(&consumer_dir)
        || file_dir == consumer_dir
        || is_ancestor(file_dir, consumer_dir)
        || is_ancestor(consumer_dir, file_dir)
        || ENTRYPOINT_DIR_NAMES.contains(&base_name(consumer_dir).to_lowercase().as_str());
    if blocked
        || importers
            .iter()
            .skip(1)
            .any(|importer| directory_of(importer) != consumer_dir)
    {
        return None;
    }
    let has_feature = importers
        .iter()
        .any(|importer| !is_composition_root(base_name(importer)));
    has_feature.then_some(consumer_dir)
}

pub(super) fn is_composition_root(name: &str) -> bool {
    COMPOSITION_ROOTS.split_whitespace().any(|root| root == name)
}

pub(super) fn skipped_file(name: &str) -> bool {
    is_composition_root(name) || name == PACKAGE_INIT || SCRIPT_INDEX_NAMES.contains(&name)
}

pub(super) fn is_shared_folder(file_dir: &str) -> bool {
    !ROOT_DIRS.contains(&file_dir) && SHARED_FOLDER_NAMES.contains(&base_name(file_dir).to_lowercase().as_str())
}

pub(super) fn has_local_outgoing(path: &str, file_dir: &str, outgoing: &Adjacency<'_>) -> bool {
    outgoing.get(path).into_iter().flatten().any(|target| {
        let target_dir = directory_of(target);
        target_dir == file_dir || is_ancestor(file_dir, target_dir)
    })
}

pub(super) fn gravity_message(path: &str, consumer_dir: &str, shared: bool) -> String {
    if shared {
        format!(
            "module '{path}' in shared folder is only imported by '{consumer_dir}'; move it into '{consumer_dir}' until a second feature needs it"
        )
    } else {
        format!(
            "module '{path}' is never used locally and only imported by '{consumer_dir}'; move it into '{consumer_dir}'"
        )
    }
}
