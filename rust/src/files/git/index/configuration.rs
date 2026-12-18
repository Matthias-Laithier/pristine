use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use rustc_hash::FxHashMap;

pub const XDG_IGNORE_FILE: &str = "git/ignore";

const CONFIG_FILE: &str = "config";
const HOME_CONFIG_FILE: &str = ".gitconfig";
const XDG_CONFIG_FILE: &str = "git/config";
const SYSTEM_CONFIG_FILE: &str = "/etc/gitconfig";

pub fn home_directory() -> Option<PathBuf> {
    env::var_os("HOME").filter(|home| !home.is_empty()).map(PathBuf::from)
}

pub fn xdg_config_home() -> Option<PathBuf> {
    match env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        Some(value) => Some(PathBuf::from(value)),
        None => home_directory().map(|home| home.join(".config")),
    }
}

pub fn expand_home(value: &str) -> PathBuf {
    match value.strip_prefix("~/") {
        Some(rest) => match home_directory() {
            Some(home) => home.join(rest),
            None => PathBuf::from(value),
        },
        None => PathBuf::from(value),
    }
}

#[derive(Debug, Default)]
pub struct Configuration {
    values: FxHashMap<String, String>,
}

impl Configuration {
    pub fn load(git_dir: &Path) -> Self {
        let mut values = FxHashMap::default();
        for path in config_paths(git_dir) {
            let Ok(contents) = fs::read_to_string(&path) else {
                continue;
            };
            parse_config(&contents, &mut values);
        }
        Self { values }
    }

    pub fn value(&self, section: &str, key: &str) -> Option<&str> {
        self.values.get(&format!("{section}.{key}")).map(String::as_str)
    }

    pub fn is_bare(&self) -> bool {
        self.value("core", "bare").is_some_and(is_enabled)
    }

    pub fn has_foreign_object_format(&self) -> bool {
        self.value("extensions", "objectformat")
            .is_some_and(|format| !format.eq_ignore_ascii_case("sha1"))
    }
}

fn is_enabled(value: &str) -> bool {
    matches!(value.to_ascii_lowercase().as_str(), "true" | "yes" | "on" | "1")
}

fn config_paths(git_dir: &Path) -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::from(SYSTEM_CONFIG_FILE)];
    paths.extend(xdg_config_home().map(|xdg| xdg.join(XDG_CONFIG_FILE)));
    paths.extend(home_directory().map(|home| home.join(HOME_CONFIG_FILE)));
    paths.push(git_dir.join(CONFIG_FILE));
    paths
}

fn section_name(rest: &str) -> String {
    rest.split(']')
        .next()
        .unwrap_or_default()
        .split(|character: char| character.is_whitespace() || character == '"')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn unquote(value: &str) -> &str {
    match value.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')) {
        Some(unquoted) => unquoted,
        None => value,
    }
}

fn parse_config(contents: &str, values: &mut FxHashMap<String, String>) {
    let mut section = String::new();
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            section = section_name(rest);
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        values.insert(
            format!("{section}.{}", name.trim().to_ascii_lowercase()),
            unquote(value.trim()).to_string(),
        );
    }
}
