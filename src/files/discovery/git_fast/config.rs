use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::files::git::GIT_ENTRY;
use crate::files::paths::realpath;

const DISALLOWED_ENV_VARS: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

pub(super) struct RepoContext {
    pub repo_root: PathBuf,
    pub git_dir: PathBuf,
    pub ignore_case: bool,
}

#[derive(Default)]
struct ConfigFlags {
    ignore_case: Option<bool>,
}

fn has_disallowed_git_env() -> bool {
    DISALLOWED_ENV_VARS.iter().any(|name| env::var_os(name).is_some())
}

fn find_repo_root(directory: &Path) -> Option<PathBuf> {
    let resolved = PathBuf::from(realpath(&directory.to_string_lossy()));
    resolved
        .ancestors()
        .find(|folder| folder.join(GIT_ENTRY).exists())
        .map(Path::to_path_buf)
}

fn is_standard_git_layout(repo_root: &Path, git_dir: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(git_dir) else {
        return false;
    };
    meta.is_dir()
        && !git_dir.join("commondir").exists()
        && !git_dir.join("info/sparse-checkout").exists()
        && !repo_root.join(".gitmodules").exists()
}

fn strip_inline_comment(value: &str) -> &str {
    let trimmed = value.trim();
    if trimmed.starts_with('"') {
        return trimmed.trim_matches('"');
    }
    trimmed.split(['#', ';']).next().map_or("", str::trim)
}

fn parse_section_header(line: &str) -> Option<String> {
    let inner = line.strip_prefix('[')?.strip_suffix(']')?.trim();
    let name = inner.split([' ', '\t', '"']).next().unwrap_or("");
    let lowered = name.to_ascii_lowercase();
    (lowered != "include" && lowered != "includeif").then_some(lowered)
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

fn apply_config_entry(section: &str, key: &str, value: &str, flags: &mut ConfigFlags) -> Option<()> {
    if key == "excludesfile" || key == "worktree" {
        return None;
    }
    if key == "bare" && parse_bool(value) != Some(false) {
        return None;
    }
    if section == "core" && key == "splitindex" && parse_bool(value) != Some(false) {
        return None;
    }
    if key == "repositoryformatversion" && value != "0" {
        return None;
    }
    if section == "core" && key == "ignorecase" {
        flags.ignore_case = parse_bool(value);
        flags.ignore_case?;
    }
    Some(())
}

fn process_config_line(line: &str, section: &mut String, flags: &mut ConfigFlags) -> Option<()> {
    if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
        return Some(());
    }
    if line.starts_with('[') {
        *section = parse_section_header(line)?;
        return Some(());
    }
    let (raw_key, value) = match line.split_once('=') {
        Some((key, val)) => (key, strip_inline_comment(val)),
        None => (strip_inline_comment(line), "true"),
    };
    let key = raw_key.trim().to_ascii_lowercase();
    apply_config_entry(section, &key, value, flags)
}

pub(super) fn parse_git_config(content: &str) -> Option<Option<bool>> {
    let mut section = String::new();
    let mut flags = ConfigFlags::default();
    for raw in content.lines() {
        process_config_line(raw.trim(), &mut section, &mut flags)?;
    }
    Some(flags.ignore_case)
}

fn read_optional_config(path: &Path) -> Option<Option<bool>> {
    if !path.try_exists().ok()? {
        return Some(None);
    }
    let content = fs::read_to_string(path).ok()?;
    parse_git_config(&content)
}

fn xdg_git_path(file: &str) -> Option<PathBuf> {
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(xdg).join("git").join(file));
    }
    env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(|home| PathBuf::from(home).join(".config/git").join(file))
}

fn global_config_paths() -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::from("/etc/gitconfig")];
    if let Some(xdg) = xdg_git_path("config") {
        paths.push(xdg);
    }
    if let Some(home) = env::var_os("HOME").filter(|value| !value.is_empty()) {
        paths.push(PathBuf::from(home).join(".gitconfig"));
    }
    paths
}

pub(super) fn global_ignore_path() -> Option<PathBuf> {
    xdg_git_path("ignore")
}

pub(super) fn resolve_standard_repo(directory: &Path) -> Option<RepoContext> {
    if has_disallowed_git_env() {
        return None;
    }
    let repo_root = find_repo_root(directory)?;
    let git_dir = repo_root.join(GIT_ENTRY);
    if !is_standard_git_layout(&repo_root, &git_dir) {
        return None;
    }
    let mut ignore_case = false;
    for path in global_config_paths() {
        if let Some(value) = read_optional_config(&path)? {
            ignore_case = value;
        }
    }
    let repo_config = fs::read_to_string(git_dir.join("config")).ok()?;
    if let Some(value) = parse_git_config(&repo_config)? {
        ignore_case = value;
    }
    Some(RepoContext {
        repo_root,
        git_dir,
        ignore_case,
    })
}
