use super::*;

use crate::audit::render::{audit_evidence_problems, audit_exit_code, evaluate_scanner, render_json, render_text};
use crate::services::osv_scanner::ScannerResult;

fn scanner(stdout: &str, returncode: i32, target_path: &str, extracted_packages: usize) -> ScannerResult {
    ScannerResult {
        stdout: stdout.to_string(),
        returncode: Some(returncode),
        problem: None,
        target_path: Some(target_path.to_string()),
        extracted_packages: Some(extracted_packages),
    }
}

fn text_report() -> AuditReport {
    let first = finding("first/uv.lock", "protobuf", "1.0", "OSV-2026-1", &[]);
    let second = finding("second/uv.lock", "protobuf", "1.0", "OSV-2026-2", &["1.1"]);
    let changed = finding("first/uv.lock", "protobuf", "2.0", "OSV-2026-3", &["2.1"]);
    AuditReport::new(
        vec![first.clone(), second, changed, first],
        vec![source("first/uv.lock", 2), source("second/uv.lock", 1)],
        strings(&["coverage incomplete"]),
    )
}

#[test]
fn text_rendering_groups_sources_versions_and_caps_only_finding_lines() {
    let report = text_report();
    let output = render_text(&report, None);
    assert_eq!(output.matches("first/uv.lock").count(), 1);
    assert_eq!(output.matches("second/uv.lock").count(), 1);
    assert_eq!(output.matches("PyPI protobuf@1.0").count(), 2);
    assert_eq!(output.matches("    - OSV-2026-1;").count(), 2);
    assert!(output.contains("first/uv.lock (lockfile)\n  2 packages; 3 advisory records"));
    assert!(output.contains("summary: 4 advisory records, 3 packages, 2 sources, 1 verification failures"));
    let capped = render_text(&report, Some(1));
    assert_eq!(capped.matches("    - ").count(), 1);
    assert!(capped.contains("  PyPI protobuf@2.0; 1 advisory record"));
    assert!(capped.contains("... 3 findings omitted"));
}

#[test]
fn json_rendering_preserves_counts_order_limits_and_ascii_escapes() {
    let mut item = finding("uv.lock", "protobuf", "1.0", "OSV-1", &[]);
    item.aliases = vec!["CVE-é-😀".to_string()];
    let report = AuditReport::new(
        vec![item, finding("uv.lock", "protobuf", "1.0", "OSV-2", &[])],
        vec![source("uv.lock", 1)],
        Vec::new(),
    );
    let output = render_json(&report, Some(1)).expect("json");
    let document: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(document["summary"]["advisory_records"], 2);
    assert_eq!(document["summary"]["omitted"], 1);
    assert_eq!(document["findings"].as_array().unwrap().len(), 1);
    assert!(output.contains("CVE-\\u00e9-\\ud83d\\ude00"));
    assert!(output.find("\"scope\"").unwrap() < output.find("\"verification_status\"").unwrap());
    assert!(output.find("\"verification_status\"").unwrap() < output.find("\"summary\"").unwrap());
}

#[test]
fn scanner_evidence_contradictions_and_exit_codes() {
    let report = parse(CLEAN);
    let result = scanner(CLEAN, 1, "/fixtures/clean/uv.lock", 1);
    assert_eq!(
        audit_evidence_problems(&result, &report),
        strings(&["OSV-Scanner exit status contradicts its advisory findings"])
    );
    let wrong = ScannerResult {
        target_path: Some("/fixtures/wrong/uv.lock".to_string()),
        ..result
    };
    assert!(
        audit_evidence_problems(&wrong, &report)
            .contains(&"native source evidence does not match the requested lockfile".to_string())
    );
    let clean = scanner(CLEAN, 0, "/fixtures/clean/uv.lock", 1);
    assert_eq!(audit_exit_code(&evaluate_scanner(&clean)), 0);
    let vulnerable = scanner(VULNERABLE, 1, "/fixtures/vulnerable/uv.lock", 2);
    assert_eq!(audit_exit_code(&evaluate_scanner(&vulnerable)), 1);
    let incomplete = ScannerResult {
        returncode: Some(0),
        ..vulnerable
    };
    assert_eq!(audit_exit_code(&evaluate_scanner(&incomplete)), 3);
}
