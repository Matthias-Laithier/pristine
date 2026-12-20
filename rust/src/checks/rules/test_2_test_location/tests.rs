use super::*;
use crate::reports::outcomes::Outcome;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
const RUST_PLACEMENT_CASES: &[(&str, &[(usize, Severity)])] = &[
    ("src/lib.rs", &[]),
    ("src/tests.rs", &[]),
    ("src/orders/tests.rs", &[]),
    ("src/orders/tests/smoke.rs", &[]),
    ("src/orders/rust_tests.rs", &[]),
    ("src/test_support.rs", &[]),
    ("src/test_location.rs", &[]),
    ("src/bin/cli/tests.rs", &[]),
    ("tests/orders.rs", &[]),
    ("tests/integration/orders_test.rs", &[]),
    ("benches/orders_test.rs", &[]),
    ("examples/test_demo.rs", &[]),
    ("scripts/test_check.rs", &[]),
    ("src/bin/orders_test.rs", &[(1, Severity::Error)]),
    ("src/bin/test_orders.rs", &[(1, Severity::Error)]),
    ("src/bin/tests.rs", &[(1, Severity::Error)]),
    ("src/__tests__/orders.rs", &[(1, Severity::Warning)]),
    (
        "crates/billing/src/payments/__tests__/fixtures.rs",
        &[(1, Severity::Warning)],
    ),
    ("orders_test.rs", &[(1, Severity::Error)]),
    ("crates/billing/test_orders.rs", &[(1, Severity::Error)]),
    ("crates/billing/orders_tests.rs", &[(1, Severity::Error)]),
    ("crates/billing/tests.rs", &[(1, Severity::Error)]),
];
struct TempTree(PathBuf);
impl TempTree {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "pristine-suite-a-test-location-{}-{label}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).expect("create temp tree");
        Self(root)
    }
    fn path(&self, path: &str) -> String {
        self.0.join(path).to_string_lossy().into_owned()
    }
}
impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn run(paths: &[&str]) -> Vec<(usize, Severity)> {
    let files: Vec<String> = paths.iter().map(|path| (*path).to_string()).collect();
    let outcomes: FxHashMap<String, Outcome> = FxHashMap::default();
    let context = PathCheckContext {
        files: &files,
        outcomes: &outcomes,
        graph_files: None,
    };
    check_test_location(&context)
        .into_iter()
        .map(|finding| (finding.line, finding.severity))
        .collect()
}
#[test]
fn test_file_location_matches_expected_placements() {
    let cases: &[(&str, &[(usize, Severity)])] = &[
        ("backend/src/test_invoice.py", &[(1, Severity::Error)]),
        ("backend/src/invoice_test.py", &[(1, Severity::Error)]),
        ("frontend/src/InvoiceList.test.jsx", &[(1, Severity::Error)]),
        ("frontend/src/invoice.spec.ts", &[(1, Severity::Error)]),
        ("frontend/src/invoice.cy.ts", &[(1, Severity::Error)]),
        ("frontend/cypress/unit/invoice.cy.ts", &[]),
        ("backend/src/invoice_test.ts", &[(1, Severity::Error)]),
        ("backend/test_generation/test_invoice.py", &[(1, Severity::Error)]),
        ("backend/tests/payments/test_invoice.py", &[]),
        ("frontend/test/InvoiceList.test.jsx", &[]),
        ("backend/integration_tests/test_invoice.py", &[]),
        ("service/src/test/java/invoice.spec.ts", &[]),
        ("backend/src/payments/tests/test_invoice.py", &[(1, Severity::Warning)]),
        ("backend/scripts/test_connection.py", &[]),
    ];
    for (path, expected) in cases {
        assert_eq!(&run(&[path])[..], *expected, "{path}");
    }
}
#[test]
fn jest_folder_inside_source_is_a_warning() {
    assert_eq!(
        run(&["frontend/src/components/__tests__/fixtures.ts"]),
        [(1, Severity::Warning)]
    );
}
#[test]
fn conftest_placement_uses_test_folders_and_root_markers() {
    let tree = TempTree::new("conftest");
    let marker = tree.0.join("backend/pyproject.toml");
    std::fs::create_dir_all(marker.parent().expect("file parent")).expect("create parent");
    std::fs::write(marker, "[project]\nname = 'billing'\n").expect("write fixture");
    assert!(run(&[&tree.path("backend/conftest.py")]).is_empty());
    assert!(run(&[&tree.path("backend/tests/conftest.py")]).is_empty());
    let warning = run(&[&tree.path("backend/src/conftest.py")]);
    assert_eq!(warning, [(1, Severity::Warning)]);
}
#[test]
fn rust_test_placement_respects_cargo_conventions_and_flags_misplaced_files() {
    for (path, expected) in RUST_PLACEMENT_CASES {
        assert_eq!(&run(&[path])[..], *expected, "{path}");
    }
}
