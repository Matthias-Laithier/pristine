//! Cached upward lookup of the nearest `tsconfig`, plus alias expansion.

use std::cell::RefCell;

use rustc_hash::FxHashMap;

use crate::imports::edges::{cwd_realpath, realpath};
use crate::imports::paths::dirname;
use crate::imports::script_imports::tsconfig_loader::{TsPathConfig, TsPathRule, dir_ts_config, norm_path};

#[derive(Debug, Default)]
pub struct TsConfigLookup {
    cache: FxHashMap<String, Option<TsPathConfig>>,
    resolved: FxHashMap<String, String>,
    git_roots: Option<FxHashMap<String, Option<String>>>,
}

impl TsConfigLookup {
    pub fn new(git_roots: Option<FxHashMap<String, Option<String>>>) -> Self {
        Self {
            git_roots,
            ..Self::default()
        }
    }

    fn resolve_abs(&mut self, path: &str) -> String {
        if let Some(cached) = self.resolved.get(path) {
            return cached.clone();
        }
        if path == "/" {
            self.resolved.insert(String::from("/"), String::from("/"));
            return String::from("/");
        }
        if path.contains("//")
            || path.contains("/./")
            || path.contains("/../")
            || path.ends_with("/.")
            || path.ends_with("/..")
            || path.ends_with('/')
        {
            let resolved = realpath(path);
            self.resolved.insert(path.to_string(), resolved.clone());
            return resolved;
        }
        let (parent, leaf) = match path.rfind('/') {
            Some(slash) => (&path[..slash], &path[slash + 1..]),
            None => ("", path),
        };
        let resolved_parent = self.resolve_abs(if parent.is_empty() { "/" } else { parent });
        let candidate = if resolved_parent == "/" {
            format!("/{leaf}")
        } else {
            format!("{resolved_parent}/{leaf}")
        };
        let resolved = match std::fs::symlink_metadata(&candidate) {
            Ok(meta) if meta.file_type().is_symlink() => realpath(&candidate),
            Ok(_) => candidate,
            Err(_) => realpath(&candidate),
        };
        self.resolved.insert(path.to_string(), resolved.clone());
        resolved
    }

    fn resolve_dir(&mut self, directory: &str, base_dir: Option<&str>) -> String {
        if directory.is_empty() || directory == "." {
            let resolved = base_dir.map(str::to_string).unwrap_or_else(cwd_realpath);
            self.resolved.insert(resolved.clone(), resolved.clone());
            return resolved;
        }
        if directory.starts_with('/') {
            return self.resolve_abs(directory);
        }
        let root = base_dir.map(str::to_string).unwrap_or_else(cwd_realpath);
        self.resolved.insert(root.clone(), root.clone());
        let candidate = if root == "/" {
            format!("/{directory}")
        } else {
            format!("{root}/{directory}")
        };
        self.resolve_abs(&candidate)
    }

    fn walk_config(&mut self, start: &str) -> Option<TsPathConfig> {
        let mut visited: Vec<String> = Vec::new();
        let mut candidate = start.to_string();
        let found: Option<TsPathConfig>;
        loop {
            if let Some(cached) = self.cache.get(&candidate) {
                found = cached.clone();
                break;
            }
            visited.push(candidate.clone());
            if let Some(config) = dir_ts_config(std::path::Path::new(&candidate)) {
                found = Some(config);
                break;
            }
            let has_git = match &self.git_roots {
                Some(roots) => match roots.get(&candidate) {
                    Some(root) => root.as_deref() == Some(candidate.as_str()),
                    None => std::path::Path::new(&candidate).join(".git").exists(),
                },
                None => std::path::Path::new(&candidate).join(".git").exists(),
            };
            if has_git {
                found = None;
                break;
            }
            let parent = dirname(&candidate);
            if parent == candidate {
                found = None;
                break;
            }
            candidate = parent.to_string();
        }
        for directory in visited {
            self.cache.insert(directory, found.clone());
        }
        found
    }

    pub fn find(&mut self, directory: &str, base_dir: Option<&str>) -> Option<TsPathConfig> {
        let start = self.resolve_dir(directory, base_dir);
        if let Some(cached) = self.cache.get(&start) {
            return cached.clone();
        }
        self.walk_config(&start)
    }
}

#[derive(Debug, Default)]
struct SessionState {
    active: usize,
    lookup: Option<TsConfigLookup>,
}

thread_local! {
    static SESSION: RefCell<SessionState> = RefCell::new(SessionState::default());
}

pub fn enter_tsconfig_cache(git_roots: Option<FxHashMap<String, Option<String>>>) {
    SESSION.with(|session| {
        let mut session = session.borrow_mut();
        session.active += 1;
        if session.lookup.is_none() {
            session.lookup = Some(TsConfigLookup::new(git_roots));
        }
    });
}

pub fn exit_tsconfig_cache() {
    SESSION.with(|session| {
        let mut session = session.borrow_mut();
        session.active = session.active.saturating_sub(1);
        if session.active == 0 {
            session.lookup = None;
        }
    });
}

/// Run a closure against the active session lookup, or a fresh lookup when no
/// session is active.
pub fn active_tsconfig_lookup<R>(action: impl FnOnce(&mut TsConfigLookup) -> R) -> R {
    SESSION.with(|session| {
        let mut session = session.borrow_mut();
        if session.active > 0 {
            if let Some(lookup) = session.lookup.as_mut() {
                return action(lookup);
            }
        }
        let mut temporary = TsConfigLookup::default();
        action(&mut temporary)
    })
}

pub fn find_ts_config(directory: &str) -> Option<TsPathConfig> {
    active_tsconfig_lookup(|lookup| lookup.find(directory, None))
}

fn rule_targets(specifier: &str, rule: &TsPathRule) -> Vec<String> {
    if !rule.has_wildcard {
        return if specifier == rule.prefix {
            rule.targets
                .iter()
                .map(|target| norm_path(&rule.base_dir, target))
                .collect()
        } else {
            Vec::new()
        };
    }
    let prefix = rule.prefix.as_str();
    let suffix = rule.suffix.as_str();
    if !specifier.starts_with(prefix)
        || (!suffix.is_empty() && !specifier.ends_with(suffix))
        || specifier.len() < prefix.len() + suffix.len()
    {
        return Vec::new();
    }
    let end = specifier.len() - suffix.len();
    let matched = &specifier[prefix.len()..end];
    rule.targets
        .iter()
        .map(|target| norm_path(&rule.base_dir, &target.replacen('*', matched, 1)))
        .collect()
}

fn relative_to_cwd(resolved: &str, cwd: &str, prefix: &str) -> String {
    if resolved == cwd {
        String::from(".")
    } else {
        resolved.strip_prefix(prefix).unwrap_or(resolved).to_string()
    }
}

pub fn alias_targets(specifier: &str, config: &TsPathConfig, current: Option<&str>) -> Vec<String> {
    let cwd = current.map(str::to_string).unwrap_or_else(cwd_realpath);
    let prefix = format!("{}/", cwd.trim_end_matches('/'));
    let mut targets = Vec::new();
    for rule in &config.rules {
        for resolved in rule_targets(specifier, rule) {
            targets.push(relative_to_cwd(&resolved, &cwd, &prefix));
        }
    }
    for base_dir in &config.base_dirs {
        let resolved = norm_path(base_dir, specifier);
        targets.push(relative_to_cwd(&resolved, &cwd, &prefix));
    }
    targets
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let counter = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "pristine-tslookup-{}-{}-{}",
                std::process::id(),
                label,
                counter
            ));
            std::fs::create_dir_all(&path).expect("temp dir");
            Self(path)
        }

        fn write(&self, name: &str, contents: &str) {
            std::fs::write(self.0.join(name), contents).expect("write fixture");
        }

        fn path(&self) -> String {
            std::fs::canonicalize(&self.0)
                .unwrap_or_else(|_| self.0.clone())
                .to_string_lossy()
                .into_owned()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fixture() -> TempDir {
        let dir = TempDir::new("fixture");
        dir.write(
            "tsconfig.base.json",
            r#"{"compilerOptions": {"paths": {"@old/*": ["legacy/*"]}}}"#,
        );
        dir.write(
            "tsconfig.json",
            r#"{"extends": "./tsconfig.base.json", "compilerOptions": {"paths": {"*": ["fallback/*"], "@/*": ["src/*"], "@/ui/*": ["src/design/*"], "@/ui/btn": ["src/special/button"]}}}"#,
        );
        std::fs::create_dir_all(dir.0.join("src/a/b")).expect("dirs");
        dir
    }

    #[test]
    fn paths_replace_inherited_and_prioritise_exact_then_longest_prefix() {
        let dir = fixture();
        let config = find_ts_config(&dir.path()).expect("config");
        let cwd = dir.path();
        assert_eq!(alias_targets("@old/foo", &config, Some(&cwd))[0], "fallback/@old/foo");
        assert_eq!(alias_targets("@/ui/btn", &config, Some(&cwd))[0], "src/special/button");
        assert_eq!(alias_targets("@/ui/card", &config, Some(&cwd))[0], "src/design/card");
    }

    #[test]
    fn lookup_walks_up_from_nested_directories() {
        let dir = fixture();
        let mut lookup = TsConfigLookup::default();
        let nested = format!("{}/src/a/b", dir.path());
        let config = lookup.find(&nested, None).expect("config");
        assert!(config.rules.iter().any(|rule| rule.pattern == "@/*"));
        // A second lookup is served from the directory cache.
        let again = lookup.find(&nested, None).expect("cached config");
        assert_eq!(config, again);
    }

    #[test]
    fn git_root_stops_the_upward_walk() {
        let dir = TempDir::new("gitstop");
        std::fs::create_dir_all(dir.0.join("project/src")).expect("dirs");
        dir.write("tsconfig.json", r#"{"compilerOptions": {"paths": {"outer/*": ["*"]}}}"#);
        std::fs::create_dir_all(dir.0.join("project/.git")).expect("git marker");
        let mut lookup = TsConfigLookup::default();
        assert!(lookup.find(&format!("{}/project/src", dir.path()), None).is_none());
    }

    #[test]
    fn alias_targets_dot_for_config_directory() {
        let config = TsPathConfig {
            base_dirs: Vec::new(),
            rules: vec![TsPathRule::new("*", "/repo", vec!["/repo/src/*".to_string()])],
        };
        assert_eq!(alias_targets("", &config, Some("/repo")), vec!["src"]);
        assert_eq!(alias_targets("app", &config, Some("/repo")), vec!["src/app"]);
    }

    #[test]
    fn session_lookup_is_reused_and_cleared() {
        let dir = fixture();
        enter_tsconfig_cache(None);
        let first = find_ts_config(&dir.path()).expect("config");
        let nested = format!("{}/src/a", dir.path());
        let second = find_ts_config(&nested).expect("config");
        assert_eq!(first, second);
        exit_tsconfig_cache();
    }
}
