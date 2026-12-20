mod discovered;
mod discovered_tests;

use std::collections::BTreeSet;

use crate::checks::definitions::FileCheck;
use crate::checks::registry::{file_checks_for, path_checks};
use crate::checks::rules::{RustFileCase, RustSource as Source, RustTarget as Target, discovered_rust_coverage};
use crate::reports::findings::{Finding, FindingKind};
use crate::syntax::{Language, ParsedFile};

fn run_rust_file_check(check: &FileCheck, case: RustFileCase) -> Result<Vec<Finding>, String> {
    let is_test = matches!(case.target, Target::Test);
    let source = match case.source {
        Source::Static(text) => text.to_string(),
        Source::Generated(build) => build(),
    };
    let parsed = ParsedFile::parse(case.path.to_string(), Language::Rust, source, is_test)?;
    assert!(
        !parsed.root().has_error(),
        "invalid Rust fixture for {}",
        check.check_id
    );
    Ok((check.run)(&parsed))
}

#[test]
fn rust_file_check_matrix_matches_advertised_registry() {
    let cases = discovered::collect_discovered_file_cases(&discovered_rust_coverage()).expect("valid file coverage");
    let mut observed = BTreeSet::new();
    for (check, case) in cases {
        assert!(
            observed.insert(check.check_id),
            "duplicate fixture for {}",
            check.check_id
        );
        let findings = run_rust_file_check(check, case).expect("parse Rust coverage fixture");
        assert!(
            findings
                .iter()
                .any(|item| item.kind == FindingKind::Code && item.check_id == check.check_id),
            "expected {} on {}, got {findings:?}",
            check.check_id,
            case.path
        );
    }
    let advertised: BTreeSet<_> = file_checks_for(Language::Rust).iter().map(|c| c.check_id).collect();
    assert_eq!(observed, advertised);
}

#[test]
fn rust_path_check_matrix_matches_advertised_registry() {
    let cases = discovered::collect_discovered_path_cases(&discovered_rust_coverage()).expect("valid path coverage");
    let mut observed = BTreeSet::new();
    for (check, case) in cases {
        assert!(
            observed.insert(check.check_id),
            "duplicate fixture for {}",
            check.check_id
        );
        discovered::run_discovered_path_case(check, case);
    }
    let advertised: BTreeSet<_> = path_checks()
        .iter()
        .filter(|check| check.languages.contains(&"rust"))
        .map(|check| check.check_id)
        .collect();
    assert_eq!(observed, advertised);
}
