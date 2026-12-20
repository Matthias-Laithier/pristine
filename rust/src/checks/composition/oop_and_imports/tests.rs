use crate::checks::definitions::CheckLanguages;
use crate::checks::registry::{file_checks, path_checks};

#[test]
fn exports_all_eight_checks_with_expected_languages() {
    let expected_file = [
        ("DEP-1", CheckLanguages::PythonAndScript),
        ("DEP-2", CheckLanguages::PythonAndScript),
        ("DEP-4", CheckLanguages::ScriptAndRust),
        ("DEP-5", CheckLanguages::All),
        ("SAFE-11", CheckLanguages::PythonAndTypeScript),
    ];
    for (id, expected_languages) in expected_file {
        let check = file_checks()
            .iter()
            .find(|check| check.check_id == id)
            .unwrap_or_else(|| panic!("{id} missing from file_checks"));
        assert_eq!(check.languages, expected_languages, "{id}");
    }
    let path_ids: Vec<_> = path_checks().iter().map(|check| check.check_id).collect();
    for id in ["DEP-3", "DEP-6", "SAFE-12"] {
        assert!(path_ids.contains(&id), "{id} missing from path_checks");
    }
}
