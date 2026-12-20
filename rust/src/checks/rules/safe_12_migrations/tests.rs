use std::path::Path;

use super::{MESSAGE, detect_edited_migrations, is_migration};
use crate::checks::composition::oop_and_imports::test_support::{
    TempDir, commit_all, git, git_available, with_current_dir,
};
use crate::reports::findings::Severity;

fn edit_fixture(temp: &TempDir) {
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
}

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
    edit_fixture(&temp);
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
    temp.write("alembic/versions/a1_add_email.py", "VALUE = 1\n");
    commit_all(temp.path(), "seed");
    temp.write("alembic/versions/a1_add_email.py", "VALUE = 2\n");
    let paths = vec!["alembic/versions/a1_add_email.py".to_string()];
    assert!(with_current_dir(temp.path(), || detect_edited_migrations(&paths)).is_empty());

    assert!(git(temp.path(), &["update-ref", "refs/remotes/origin/main", "HEAD"]));
    temp.write("alembic/versions/a1_add_email.py", "VALUE   = 1\n");
    assert!(with_current_dir(temp.path(), || detect_edited_migrations(&paths)).is_empty());
}

#[test]
fn recognizes_diesel_and_seaorm_rust_migrations() {
    for path in [
        "migrations/2024-01-15-120000_create_posts/up.sql",
        "migrations/2024-01-15-120000_create_posts/down.sql",
        "migrations/20240115120000_diesel_initial/up.sql",
        "db/migrations/2024-01-15-120000-0001_add_index/down.sql",
        "migration/src/m20220101_000001_create_table.rs",
        "crates/migration/src/m20240315_000002_add_users.rs",
        "migrations/m20220101_000001_create_table.rs",
        "migrations/src/m20220101_000001_create_table.rs",
    ] {
        assert!(is_migration(Path::new(path)), "expected migration: {path}");
    }
    for path in [
        "migrations/seed/up.sql",
        "migrations/2024-01-15-120000_create_posts/notes.sql",
        "queries/2024-01-15-120000_create_posts/up.sql",
        "migration/src/lib.rs",
        "migration/src/m2022_short.rs",
        "src/m20220101_000001_create_table.rs",
        "tests/migration/src/m20220101_000001_create_table.rs",
        "tests/migrations/2024-01-15-120000_create_posts/up.sql",
    ] {
        assert!(!is_migration(Path::new(path)), "unexpected migration: {path}");
    }
}

#[test]
fn reports_edited_merged_diesel_and_seaorm_migrations() {
    if !git_available() {
        return;
    }
    let temp = TempDir::new("safe12-rust-migrations");
    let diesel = "migrations/2024-01-15-120000_create_posts/up.sql";
    let seaorm = "migration/src/m20220101_000001_create_table.rs";
    temp.write(diesel, "CREATE TABLE posts (id INT);\n");
    temp.write(seaorm, "pub struct Migration;\n");
    commit_all(temp.path(), "seed");
    assert!(git(temp.path(), &["update-ref", "refs/remotes/origin/main", "HEAD"]));
    temp.write(diesel, "CREATE TABLE posts (id BIGINT);\n");
    temp.write(seaorm, "pub struct Migration { pub v: i32 }\n");
    let paths = vec![diesel.to_string(), seaorm.to_string()];
    let found = with_current_dir(temp.path(), || detect_edited_migrations(&paths));
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].path, diesel);
    assert_eq!(found[1].path, seaorm);
    assert!(
        found
            .iter()
            .all(|finding| finding.severity == Severity::Error && finding.message == MESSAGE)
    );
}
