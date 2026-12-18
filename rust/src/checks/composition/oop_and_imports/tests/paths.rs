use std::path::Path;

use super::super::path_checks::imports::{check_export_contract, cycle_finding, detect_import_cycles, has_graph_file};
use super::super::path_checks::migrations::{MESSAGE, detect_edited_migrations, is_migration};
use super::support::{TempDir, commit_all, git, git_available, lines, parse, with_current_dir};
use crate::imports::cycles::ImportCycle;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::Language;

const INDEX: &str = "export * from \"./delivery\";\nexport * from \"./types\";\nexport * as rendering from \"./rendering\";\nexport { sendInvoice } from \"./sending\";\nexport * from \"@invoices/core\";\n";

fn export_findings(path: &str, language: Language) -> Vec<Finding> {
    check_export_contract(&parse(path, INDEX, language))
}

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
fn reports_only_relative_star_exports_in_index() {
    let found = export_findings("invoices/index.ts", Language::TypeScript);
    assert_eq!(lines(&found), [1, 2]);
    assert_eq!(
        found[0].message,
        "index re-exports every name of \"./delivery\"; export the public names explicitly"
    );
    assert!(export_findings("invoices/billing.js", Language::JavaScript).is_empty());
}

#[test]
fn exempts_tests_and_python() {
    assert!(export_findings("tests/invoices/index.ts", Language::TypeScript).is_empty());
    let parsed = parse(
        "invoices/__init__.py",
        "from .delivery import send_invoice\n",
        Language::Python,
    );
    assert!(check_export_contract(&parsed).is_empty());
}

#[test]
fn reports_cycle_with_first_import_line_and_component_size() {
    let cycle = ImportCycle {
        path: vec!["cart.py".to_string(), "price.py".to_string(), "cart.py".to_string()],
        component_size: 3,
    };
    let finding = cycle_finding(&cycle, 1);
    assert_eq!(finding.path, "cart.py");
    assert_eq!(finding.line, 1);
    assert_eq!(finding.severity, Severity::Error);
    assert_eq!(
        finding.message,
        concat!(
            "import cycle cart.py -> price.py -> cart.py, one of the cycles among 3 mutually dependent files; move the shared contract into a lower-level module that depends on neither side, ",
            "invert one dependency through a contract wired at the composition root, or merge modules that cannot be separated"
        )
    );
}

#[test]
fn detects_python_cycle_from_repository_graph() {
    let temp = TempDir::new("dep3-cycle");
    temp.write("orders.py", "import invoices\n");
    temp.write("invoices.py", "def total():\n    from orders import save\n");
    commit_all(temp.path(), "fixture");
    let paths = vec!["orders.py".to_string(), "invoices.py".to_string()];
    let found = with_current_dir(temp.path(), || detect_import_cycles(&paths, &paths));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path, "invoices.py");
    assert_eq!(found[0].line, 2);
    assert!(
        found[0]
            .message
            .starts_with("import cycle invoices.py -> orders.py -> invoices.py;")
    );
}

#[test]
fn ignores_paths_without_graph_sources() {
    assert!(!has_graph_file(&["README.md".to_string()]));
    assert!(has_graph_file(&["src/orders.py".to_string()]));
    assert!(detect_import_cycles(&["README.md".to_string()], &["README.md".to_string()]).is_empty());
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
