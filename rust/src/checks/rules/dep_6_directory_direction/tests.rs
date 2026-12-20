use super::detect_directory_direction;
use crate::checks::composition::oop_and_imports::test_support::{TempDir, commit_all, with_current_dir};
use crate::reports::findings::Severity;

fn write_fixture(temp: &TempDir, files: &[(&str, &str)]) -> Vec<String> {
    for (path, source) in files {
        temp.write(path, source);
    }
    commit_all(temp.path(), "fixture");
    files.iter().map(|(path, _)| (*path).to_string()).collect()
}

#[test]
fn flags_bidirectional_directories_without_file_cycle() {
    let temp = TempDir::new("dep6-cross");
    let paths = write_fixture(
        &temp,
        &[
            ("pkg/__init__.py", ""),
            ("pkg/auth/__init__.py", ""),
            ("pkg/auth/service.py", "from pkg.billing.models import Invoice\n"),
            ("pkg/auth/models.py", "class User:\n    pass\n"),
            ("pkg/billing/__init__.py", ""),
            ("pkg/billing/service.py", "from pkg.auth.models import User\n"),
            ("pkg/billing/models.py", "class Invoice:\n    pass\n"),
        ],
    );
    let found = with_current_dir(temp.path(), || detect_directory_direction(&paths, &paths));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].severity, Severity::Error);
    assert!(found[0].message.starts_with("bidirectional directory dependency "));
}

#[test]
fn allows_one_way_directory_dependencies() {
    let temp = TempDir::new("dep6-one-way");
    let paths = write_fixture(
        &temp,
        &[
            ("pkg/__init__.py", ""),
            ("pkg/api/__init__.py", ""),
            ("pkg/api/routes.py", "from pkg.services.orders import create_order\n"),
            ("pkg/services/__init__.py", ""),
            ("pkg/services/orders.py", "from pkg.domain.order import ORDER_ID\n"),
            ("pkg/domain/__init__.py", ""),
            ("pkg/domain/order.py", "ORDER_ID = 1\n"),
        ],
    );
    assert!(with_current_dir(temp.path(), || detect_directory_direction(&paths, &paths)).is_empty());
}

#[test]
fn flags_parent_child_coupling() {
    let temp = TempDir::new("dep6-parent");
    let paths = write_fixture(
        &temp,
        &[
            ("pkg/__init__.py", ""),
            ("pkg/app.py", "from pkg.sub.a import A\n"),
            ("pkg/sub/__init__.py", ""),
            ("pkg/sub/a.py", "A = 1\n"),
            ("pkg/sub/b.py", "from pkg.app import run\n"),
        ],
    );
    let found = with_current_dir(temp.path(), || detect_directory_direction(&paths, &paths));
    assert_eq!(found.len(), 1);
    assert!(
        found[0]
            .message
            .starts_with("bidirectional parent-child directory dependency pkg <-> pkg/sub ")
    );
}
