use super::{cycle_finding, detect_import_cycles, has_graph_file};
use crate::checks::composition::oop_and_imports::test_support::{TempDir, commit_all, with_current_dir};
use crate::imports::cycles::ImportCycle;
use crate::reports::findings::Severity;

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
