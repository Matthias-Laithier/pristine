use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use std::sync::LazyLock;

use regex::Regex;

use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::files::git::{edited_since_default_branch, repository_root};
use crate::files::path_roles::{is_test_path, is_vendored};
use crate::files::paths::{PathResolver, current_dir, dirname, join_path, python_name, python_suffix};
use crate::reports::findings::{Finding, Severity};

const CHECK_ID: &str = "SAFE-12";
pub(crate) const MESSAGE: &str = "migration already merged on the default branch was edited; environments that ran it keep the old schema. Restore it and ship the change as a new migration";
const MIGRATIONS_FOLDER: &str = "migrations";
static NUMBERED_MIGRATION: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\A(?:\d+_\w+\.py|\d+[_.-].*\.sql)\z").ok());
static PRISMA_MIGRATION_FOLDER: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\A\d+_.+\z").ok());
static GIT_PATHSPEC: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^:|[*?\[\\]").ok());

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Changes to Merged Migrations",
    summary: concat!(
        "Migration files (Alembic versions/, Django and SQL numbered migrations/, Prisma migration.sql) that exist on the origin default branch and whose content differs from it in the working tree or on the current branch; ",
        "whitespace-only edits and unknown git state are not reported."
    ),
    run: run_edited_migrations,
};

type Names = Vec<(String, String)>;
type Roots = HashMap<PathBuf, Names>;

fn matches(regex: &LazyLock<Option<Regex>>, text: &str) -> bool {
    regex.as_ref().is_some_and(|regex| regex.is_match(text))
}

fn file_name(path: &Path) -> Option<&str> {
    path.file_name().and_then(|name| name.to_str())
}

fn relative_string(path: &Path) -> String {
    if path.as_os_str().is_empty() {
        ".".to_string()
    } else {
        path.to_string_lossy().into_owned()
    }
}

fn relative(location: &Path, root: &Path) -> String {
    if let Ok(stripped) = location.strip_prefix(root) {
        return relative_string(stripped);
    }
    let left: Vec<_> = location.components().collect();
    let right: Vec<_> = root.components().collect();
    let common = left
        .iter()
        .zip(&right)
        .take_while(|(left, right)| left == right)
        .count();
    let mut path = PathBuf::new();
    for _ in right[common..]
        .iter()
        .filter(|component| matches!(component, Component::Normal(_)))
    {
        path.push("..");
    }
    for component in &left[common..] {
        path.push(component.as_os_str());
    }
    relative_string(&path)
}

pub(crate) fn is_migration(path: &Path) -> bool {
    if is_test_path(path) || is_vendored(path) {
        return false;
    }
    let text = path.to_string_lossy();
    let name = python_name(&text);
    let parts: Vec<&str> = path
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect();
    let parent = path.parent();
    let alembic = python_suffix(name) == ".py"
        && name != "__init__.py"
        && matches!(parts.as_slice(), [.., "alembic" | "migrations", "versions", _]);
    let numbered = parent.and_then(file_name) == Some(MIGRATIONS_FOLDER) && matches(&NUMBERED_MIGRATION, name);
    let prisma = name == "migration.sql"
        && parent
            .and_then(file_name)
            .is_some_and(|folder| matches(&PRISMA_MIGRATION_FOLDER, folder))
        && parent.and_then(Path::parent).and_then(file_name) == Some(MIGRATIONS_FOLDER);
    alembic || numbered || prisma
}

fn group_roots(migrations: &[String]) -> Roots {
    let resolver = PathResolver::with_cache_ancestors();
    let cwd = current_dir();
    let mut roots: HashMap<String, Option<PathBuf>> = HashMap::new();
    let mut by_root = Roots::new();
    for path in migrations {
        let location = resolver.resolve(&join_path(&cwd, path), None, None);
        let location = Path::new(&location);
        let parent = location.parent().unwrap_or(Path::new(""));
        let root = roots
            .entry(parent.to_string_lossy().into_owned())
            .or_insert_with(|| repository_root(parent));
        if let Some(root) = root {
            by_root
                .entry(root.clone())
                .or_default()
                .push((path.clone(), relative(location, root)));
        }
    }
    by_root
}

fn directory_target(path: &str) -> String {
    match dirname(path) {
        "" => ".".to_string(),
        directory => directory.to_string(),
    }
}

fn edited_paths(root: &Path, paths: &[String]) -> HashSet<String> {
    let targets: Vec<String> = if paths.iter().any(|path| matches(&GIT_PATHSPEC, path)) {
        paths.to_vec()
    } else {
        paths
            .iter()
            .map(|path| directory_target(path))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    };
    edited_since_default_branch(root, &targets)
        .unwrap_or_default()
        .into_iter()
        .collect()
}

fn migration_paths(paths: &[String]) -> Vec<String> {
    paths
        .iter()
        .filter(|path| {
            (path.ends_with(".py") || path.ends_with(".sql"))
                && (path.contains(MIGRATIONS_FOLDER) || path.contains("versions"))
                && is_migration(Path::new(path))
        })
        .cloned()
        .collect()
}

pub(crate) fn detect_edited_migrations(paths: &[String]) -> Vec<Finding> {
    let migrations = migration_paths(paths);
    if migrations.is_empty() {
        return Vec::new();
    }
    let mut reported = HashSet::new();
    for (root, names) in group_roots(&migrations) {
        let relatives: Vec<String> = names.iter().map(|(_, relative)| relative.clone()).collect();
        let edited = edited_paths(&root, &relatives);
        reported.extend(
            names
                .into_iter()
                .filter(|(_, relative)| edited.contains(relative))
                .map(|(path, _)| path),
        );
    }
    let mut seen = HashSet::new();
    migrations
        .into_iter()
        .filter(|path| reported.contains(path) && seen.insert(path.clone()))
        .map(|path| Finding::code(path, 1, CHECK_ID, Severity::Error, MESSAGE))
        .collect()
}

fn run_edited_migrations(context: &PathCheckContext<'_>) -> Vec<Finding> {
    detect_edited_migrations(context.files)
}
