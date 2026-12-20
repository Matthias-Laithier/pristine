mod rust_exemptions;

use crate::checks::registry::file_checks;
use crate::reports::findings::Finding;
use crate::syntax::Language;

fn rust(check_id: &str, path: &str, source: &str) -> Vec<Finding> {
    let check = file_checks()
        .iter()
        .find(|check| check.check_id == check_id)
        .expect("registered check");
    (check.run)(&super::common::parse(path, Language::Rust, source))
}

#[test]
fn exports_expected_file_check_metadata() {
    let expected = [
        "SAFE-3", "SAFE-4", "SAFE-5", "SAFE-7", "SAFE-8", "SAFE-17", "SAFE-18", "SAFE-19",
    ];
    let registered: Vec<_> = file_checks().iter().map(|check| check.check_id).collect();
    for check_id in expected {
        assert!(registered.contains(&check_id), "missing registered check {check_id}");
    }
}
