use std::path::{Component, Path, PathBuf};

use crate::files::git::index::{Configuration, Repository, XDG_IGNORE_FILE, expand_home, xdg_config_home};
use crate::files::paths::realpath;

use super::consts::{
    CACHED_OPTION, DIRECTORY_SEPARATOR, EXCLUDE_STANDARD_OPTION, NATIVE_PATHSPEC_MAGIC, NATIVE_UNSUPPORTED_VARIABLES,
    OTHERS_OPTION,
};
use super::ignore::{Layer, ancestor_layers};
use super::untracked::{native_selected, native_untracked, without_prefix};

fn native_option_kinds(options: &[&str]) -> Option<(bool, bool)> {
    let mut cached = false;
    let mut untracked = false;
    let mut exclude_standard = false;
    for option in options {
        match *option {
            CACHED_OPTION => cached = true,
            OTHERS_OPTION => untracked = true,
            EXCLUDE_STANDARD_OPTION => exclude_standard = true,
            _ => return None,
        }
    }
    ((!untracked || exclude_standard) && (cached || untracked)).then_some((cached, untracked))
}

fn has_escape_segment(path: &str) -> bool {
    path.split(DIRECTORY_SEPARATOR)
        .any(|part| part.is_empty() || part == "." || part == "..")
}

fn native_targets(paths: &[String]) -> Option<Vec<String>> {
    let mut targets: Vec<String> = Vec::with_capacity(paths.len());
    for path in paths {
        if path.is_empty() || path.starts_with(DIRECTORY_SEPARATOR) || path.contains(NATIVE_PATHSPEC_MAGIC) {
            return None;
        }
        let trimmed = path.trim_end_matches(DIRECTORY_SEPARATOR);
        if trimmed.is_empty() || trimmed == "." {
            continue;
        }
        if has_escape_segment(trimmed) {
            return None;
        }
        targets.push(trimmed.to_string());
    }
    Some(targets)
}

fn native_prefix(directory: &Path, worktree: &Path) -> Option<String> {
    let relative = directory.strip_prefix(worktree).ok()?;
    let mut prefix = String::new();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return None;
        };
        if !prefix.is_empty() {
            prefix.push(DIRECTORY_SEPARATOR);
        }
        prefix.push_str(name.to_str()?);
    }
    Some(prefix)
}

fn native_configuration(directory: &Path) -> Option<(Repository, Configuration, String)> {
    let environment_supported = NATIVE_UNSUPPORTED_VARIABLES
        .iter()
        .all(|name| std::env::var_os(name).is_none());
    if !environment_supported {
        return None;
    }
    let directory = PathBuf::from(realpath(&directory.to_string_lossy()));
    let repository = Repository::discover(&directory)?;
    let configuration = Configuration::load(repository.git_dir());
    let supported = !configuration.is_bare()
        && configuration.value("core", "worktree").is_none()
        && !configuration.has_foreign_object_format();
    let prefix = native_prefix(&directory, repository.worktree())?;
    supported.then_some((repository, configuration, prefix))
}

fn global_excludes_path(configuration: &Configuration) -> Option<PathBuf> {
    match configuration.value("core", "excludesfile") {
        Some(value) if !value.is_empty() => Some(expand_home(value)),
        Some(_) => None,
        None => xdg_config_home().map(|home| home.join(XDG_IGNORE_FILE)),
    }
}

pub(crate) fn seed_layers(repository: &Repository, configuration: &Configuration, prefix: &str) -> Vec<Layer> {
    let mut layers: Vec<Layer> = Vec::new();
    layers.extend(global_excludes_path(configuration).and_then(|path| Layer::load("", &path)));
    layers.extend(Layer::load("", &repository.info_exclude_path()));
    layers.extend(ancestor_layers(repository.worktree(), prefix));
    layers
}

fn selected_index_entries(indexed: &[String], prefix: &str, targets: &[String]) -> Vec<String> {
    indexed
        .iter()
        .filter_map(|name| without_prefix(name, prefix))
        .filter(|relative| native_selected(relative, targets))
        .map(str::to_string)
        .collect()
}

pub(crate) fn native_ls_files(directory: &Path, options: &[&str], paths: &[String]) -> Option<Vec<String>> {
    let (cached, untracked) = native_option_kinds(options)?;
    let targets = native_targets(paths)?;
    let (repository, configuration, prefix) = native_configuration(directory)?;
    let indexed = repository.index_paths()?;
    let mut names: Vec<String> = Vec::new();
    if untracked {
        let layers = seed_layers(&repository, &configuration, &prefix);
        names.extend(native_untracked(&repository, &indexed, &layers, &prefix, &targets));
    }
    if cached {
        names.extend(selected_index_entries(&indexed, &prefix, &targets));
    }
    Some(names)
}
