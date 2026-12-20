mod roots;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::path::{Component, Path};
use std::sync::LazyLock;

use rayon::prelude::*;
use regex::Regex;
use rustc_hash::FxHashSet;

use crate::checks::definitions::{FindingScope, PathCheck, PathCheckContext};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::files::git::edited_since_default_branch;
use crate::files::path_roles::{is_test_path, is_vendored};
use crate::files::paths::{dirname, python_name, python_suffix};
use crate::reports::findings::{Finding, Severity};

use roots::{Names, group_roots};

const CHECK_ID: &str = "SAFE-12";
const MESSAGE: &str = "migration already merged on the default branch was edited; environments that ran it keep the old schema. Restore it and ship the change as a new migration";
const MIGRATIONS_FOLDER: &str = "migrations";
static NUMBERED_MIGRATION: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\A(?:\d+_\w+\.py|\d+[_.-].*\.sql)\z").ok());
static PRISMA_MIGRATION_FOLDER: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\A\d+_.+\z").ok());
static DIESEL_MIGRATION_FOLDER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\A(?:\d{4}-\d{2}-\d{2}-\d{6}(?:-\d+)?|\d{14})_.+\z").ok());
static SEAORM_MIGRATION: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\Am\d{8}_\d{6}_[A-Za-z0-9_]+\.rs\z").ok());
static GIT_PATHSPEC: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^:|[*?\[\\]").ok());

pub const CHECK: PathCheck = PathCheck {
    languages: &["python", "sql", "rust"],
    check_id: CHECK_ID,
    anchor: FindingScope::File,
    facts: &[],
    title: "Changes to Merged Migrations",
    summary: concat!(
        "Migration files (Alembic versions/, Django and SQL numbered migrations/, Prisma migration.sql, Diesel timestamped up.sql/down.sql, and SeaORM numbered .rs migrations) that exist on the origin default branch and whose content differs from it in the working tree or on the current branch; ",
        "whitespace-only edits and unknown git state are not reported."
    ),
    run: run_edited_migrations,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::merged_migration(
    "migration/src/m20240101_000001_create_users.rs",
    "pub fn up() -> &'static str { \"CREATE TABLE users (id INT);\" }\n",
    "pub fn up() -> &'static str { \"CREATE TABLE users (id INT, email TEXT);\" }\n",
));

fn matches(regex: &LazyLock<Option<Regex>>, text: &str) -> bool {
    regex.as_ref().is_some_and(|regex| regex.is_match(text))
}

fn file_name(path: &Path) -> Option<&str> {
    path.file_name().and_then(|name| name.to_str())
}

fn in_migrations_subfolder(parent: Option<&Path>, pattern: &LazyLock<Option<Regex>>) -> bool {
    parent
        .and_then(file_name)
        .is_some_and(|folder| matches(pattern, folder))
        && parent.and_then(Path::parent).and_then(file_name) == Some(MIGRATIONS_FOLDER)
}

fn is_rust_migration(name: &str, parent: Option<&Path>, parts: &[&str]) -> bool {
    let diesel = matches!(name, "up.sql" | "down.sql") && in_migrations_subfolder(parent, &DIESEL_MIGRATION_FOLDER);
    let seaorm = matches(&SEAORM_MIGRATION, name)
        && matches!(
            parts,
            [.., "migration" | "migrations", "src", _] | [.., "migration" | "migrations", _]
        );
    diesel || seaorm
}

fn is_migration(path: &Path) -> bool {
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
    let prisma = name == "migration.sql" && in_migrations_subfolder(parent, &PRISMA_MIGRATION_FOLDER);
    alembic || numbered || prisma || is_rust_migration(name, parent, &parts)
}

fn edited_paths(root: &Path, paths: &[String]) -> FxHashSet<String> {
    let dir_of = |path: &String| Some(dirname(path)).filter(|d| !d.is_empty()).unwrap_or(".").to_string();
    let targets: Vec<String> = if paths.iter().any(|path| matches(&GIT_PATHSPEC, path)) {
        paths.to_vec()
    } else {
        paths.iter().map(dir_of).collect::<BTreeSet<_>>().into_iter().collect()
    };
    edited_since_default_branch(root, &targets).unwrap_or_default()
}

fn reported_for_root(root: &Path, names: Names) -> Vec<String> {
    let relatives: Vec<String> = names.iter().map(|(_, relative)| relative.clone()).collect();
    let edited = edited_paths(root, &relatives);
    names
        .into_iter()
        .filter(|(_, relative)| edited.contains(relative))
        .map(|(path, _)| path)
        .collect()
}

fn migration_paths(paths: &[String]) -> Vec<String> {
    paths
        .iter()
        .filter(|path| {
            (path.ends_with(".py") || path.ends_with(".sql") || path.ends_with(".rs"))
                && (path.contains("migration") || path.contains("versions"))
                && is_migration(Path::new(path))
        })
        .cloned()
        .collect()
}

fn detect_edited_migrations(paths: &[String]) -> Vec<Finding> {
    let migrations = migration_paths(paths);
    if migrations.is_empty() {
        return Vec::new();
    }
    let by_root = group_roots(&migrations);
    let reported: FxHashSet<String> = if by_root.len() > 1 {
        by_root
            .into_par_iter()
            .flat_map(|(root, names)| reported_for_root(&root, names))
            .collect()
    } else {
        by_root
            .into_iter()
            .flat_map(|(root, names)| reported_for_root(&root, names))
            .collect()
    };
    let mut seen = FxHashSet::default();
    migrations
        .into_iter()
        .filter(|path| reported.contains(path) && seen.insert(path.clone()))
        .map(|path| Finding::code(path, 1, CHECK_ID, Severity::Error, MESSAGE))
        .collect()
}

fn run_edited_migrations(context: &PathCheckContext<'_>) -> Vec<Finding> {
    detect_edited_migrations(context.files)
}
