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
const MIGRATIONS_FOLDER: &str = "migrations";
const MESSAGE: &str = "migration already merged on the default branch was edited; environments that ran it keep the old schema. Restore it and ship the change as a new migration";

static NUMBERED_MIGRATION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A(?:\d+_\w+\.py|\d+[_.-].*\.sql)\z").expect("valid numbered migration regex"));
static PRISMA_MIGRATION_FOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A\d+_.+\z").expect("valid Prisma migration folder regex"));
static GIT_PATHSPEC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^:|[*?\[\\]").expect("valid git pathspec regex"));

fn normal_parts(path: &Path) -> Vec<&str> {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect()
}

fn is_migration(path: &Path) -> bool {
    let path_text = path.to_string_lossy();
    let name = python_name(&path_text);
    let parts = normal_parts(path);
    let alembic = python_suffix(name) == ".py"
        && name != "__init__.py"
        && parts.len() >= 3
        && matches!(
            &parts[parts.len() - 3..parts.len() - 1],
            ["alembic", "versions"] | ["migrations", "versions"]
        );
    let parent = path.parent().and_then(Path::file_name).and_then(|name| name.to_str());
    let numbered = parent == Some(MIGRATIONS_FOLDER) && NUMBERED_MIGRATION.is_match(name);
    let prisma = name == "migration.sql"
        && path.parent().is_some_and(|folder| {
            folder
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| PRISMA_MIGRATION_FOLDER.is_match(name))
                && folder.parent().and_then(Path::file_name).and_then(|name| name.to_str()) == Some(MIGRATIONS_FOLDER)
        });
    (alembic || numbered || prisma) && !is_test_path(path) && !is_vendored(path)
}

fn may_be_migration(path: &str) -> bool {
    (path.ends_with(".py") || path.ends_with(".sql")) && (path.contains(MIGRATIONS_FOLDER) || path.contains("versions"))
}

fn relative_path(location: &str, root: &Path) -> String {
    let path = Path::new(location);
    if let Ok(relative) = path.strip_prefix(root) {
        return if relative.as_os_str().is_empty() {
            ".".to_string()
        } else {
            relative.to_string_lossy().into_owned()
        };
    }
    let left: Vec<_> = path.components().collect();
    let right: Vec<_> = root.components().collect();
    let common = left
        .iter()
        .zip(&right)
        .take_while(|(left, right)| left == right)
        .count();
    let mut relative = PathBuf::new();
    for component in &right[common..] {
        if matches!(component, Component::Normal(_)) {
            relative.push("..");
        }
    }
    for component in &left[common..] {
        relative.push(component.as_os_str());
    }
    if relative.as_os_str().is_empty() {
        ".".to_string()
    } else {
        relative.to_string_lossy().into_owned()
    }
}

fn edited_paths(root: &Path, paths: &[String]) -> HashSet<String> {
    if paths.iter().any(|path| GIT_PATHSPEC.is_match(path)) {
        return edited_since_default_branch(root, paths)
            .unwrap_or_default()
            .into_iter()
            .collect();
    }
    let directories: BTreeSet<String> = paths
        .iter()
        .map(|path| {
            let directory = dirname(path);
            if directory.is_empty() {
                ".".to_string()
            } else {
                directory.to_string()
            }
        })
        .collect();
    let directories: Vec<String> = directories.into_iter().collect();
    edited_since_default_branch(root, &directories)
        .unwrap_or_default()
        .into_iter()
        .collect()
}

fn detect_edited_migrations(paths: &[String]) -> Vec<Finding> {
    let migrations: Vec<String> = paths
        .iter()
        .filter(|path| may_be_migration(path) && is_migration(Path::new(path)))
        .cloned()
        .collect();
    if migrations.is_empty() {
        return Vec::new();
    }
    let resolver = PathResolver::with_cache_ancestors();
    let cwd = current_dir();
    let mut roots: HashMap<String, Option<PathBuf>> = HashMap::new();
    let mut by_root: Vec<(PathBuf, Vec<(String, String)>)> = Vec::new();
    for path in &migrations {
        let location = resolver.resolve(&join_path(&cwd, path), None, None);
        let directory = Path::new(&location)
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_string_lossy()
            .into_owned();
        let root = roots
            .entry(directory)
            .or_insert_with(|| repository_root(Path::new(&location).parent().unwrap_or_else(|| Path::new(""))))
            .clone();
        let Some(root) = root else {
            continue;
        };
        let relative = relative_path(&location, &root);
        if let Some((_, names)) = by_root.iter_mut().find(|(candidate, _)| candidate == &root) {
            names.push((path.clone(), relative));
        } else {
            by_root.push((root, vec![(path.clone(), relative)]));
        }
    }
    let mut reported = HashSet::new();
    for (root, names) in by_root {
        let relatives: Vec<String> = names.iter().map(|(_, relative)| relative.clone()).collect();
        let edited = edited_paths(&root, &relatives);
        for (path, relative) in names {
            if edited.contains(&relative) {
                reported.insert(path);
            }
        }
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

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Changes to Merged Migrations",
    summary: "Migration files (Alembic versions/, Django and SQL numbered migrations/, Prisma migration.sql) that exist on the origin default branch and whose content differs from it in the working tree or on the current branch; whitespace-only edits and unknown git state are not reported.",
    run: run_edited_migrations,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::composition::oop_and_imports::test_support::{
        TempDir, commit_all, git, git_available, init_repo, with_current_dir,
    };

    #[test]
    fn recognizes_only_supported_migration_layouts() {
        for path in [
            "alembic/versions/a1_add_email.py",
            "migrations/versions/9f2c_add_email.py",
            "shop/migrations/0001_initial.py",
            "migrations/000001_create_orders.up.sql",
            "prisma/migrations/20240101000000_init/migration.sql",
        ] {
            assert!(is_migration(Path::new(path)), "{path}");
        }
        for path in [
            "shop/migrations/__init__.py",
            "tests/migrations/0001_initial.py",
            "migrations/schema.sql",
            "vendor/migrations/0001_initial.py",
        ] {
            assert!(!is_migration(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn reports_only_content_edited_merged_migration() {
        if !git_available() {
            return;
        }
        let temp = TempDir::new("safe12-edited");
        init_repo(temp.path());
        temp.write(
            "alembic/versions/a1_add_email.py",
            "def upgrade(op):\n    op.add_column('customers', 'email')\n",
        );
        temp.write("billing.py", "RATE = 1\n");
        commit_all(temp.path(), "seed");
        assert!(git(temp.path(), &["update-ref", "refs/remotes/origin/main", "HEAD"]));
        temp.write(
            "alembic/versions/a1_add_email.py",
            "def upgrade(op):\n    op.rename_column('customers', 'email', 'contact_email')\n",
        );
        temp.write("billing.py", "RATE = 2\n");
        temp.write(
            "alembic/versions/b2_add_phone.py",
            "def upgrade(op):\n    op.add_column('customers', 'phone')\n",
        );
        let paths = vec![
            "alembic/versions/a1_add_email.py".to_string(),
            "alembic/versions/b2_add_phone.py".to_string(),
            "billing.py".to_string(),
        ];
        let found = with_current_dir(temp.path(), || detect_edited_migrations(&paths));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, "alembic/versions/a1_add_email.py");
        assert_eq!(found[0].line, 1);
        assert_eq!(found[0].severity, Severity::Error);
        assert_eq!(found[0].message, MESSAGE);
    }

    #[test]
    fn unknown_git_state_and_whitespace_only_edits_are_not_reported() {
        if !git_available() {
            return;
        }
        let temp = TempDir::new("safe12-unknown");
        init_repo(temp.path());
        temp.write("alembic/versions/a1_add_email.py", "VALUE = 1\n");
        commit_all(temp.path(), "seed");
        temp.write("alembic/versions/a1_add_email.py", "VALUE = 2\n");
        let paths = vec!["alembic/versions/a1_add_email.py".to_string()];
        assert!(with_current_dir(temp.path(), || detect_edited_migrations(&paths)).is_empty());

        assert!(git(temp.path(), &["update-ref", "refs/remotes/origin/main", "HEAD"]));
        temp.write("alembic/versions/a1_add_email.py", "VALUE   = 1\n");
        assert!(with_current_dir(temp.path(), || detect_edited_migrations(&paths)).is_empty());
    }
}
