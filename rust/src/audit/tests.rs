use serde_json::{Value, json};

use crate::audit::models::{AuditReport, DependencyFinding, SourceEvidence};
use crate::audit::osv_json::{parse, parse_osv_json};
use crate::audit::render::{audit_evidence_problems, audit_exit_code, evaluate_scanner, render_json, render_text};
use crate::services::osv_scanner::ScannerResult;

const VULNERABLE: &str = include_str!("../../../tests/fixtures/audit/vulnerable.json");
const CLEAN: &str = include_str!("../../../tests/fixtures/audit/clean.json");

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

fn native_package() -> Value {
    let document: Value = serde_json::from_str(VULNERABLE).unwrap();
    document["results"][0]["packages"][1].clone()
}

fn native_output(packages: Vec<Value>) -> String {
    json!({
        "results": [{
            "source": {"path": "/fixtures/vulnerable/uv.lock", "type": "lockfile"},
            "packages": packages,
        }]
    })
    .to_string()
}

fn finding(source: &str, package: &str, version: &str, advisory: &str, fixed: &[&str]) -> DependencyFinding {
    DependencyFinding {
        source_path: source.to_string(),
        source_type: "lockfile".to_string(),
        package: package.to_string(),
        version: version.to_string(),
        ecosystem: "PyPI".to_string(),
        advisory_id: advisory.to_string(),
        aliases: Vec::new(),
        fixed_versions: strings(fixed),
    }
}

#[test]
fn replays_vulnerable_fixture_with_identity_aliases_and_fixed_context() {
    let report = parse(VULNERABLE);
    assert!(!report.verification_failed());
    assert_eq!(report.problems, Vec::<String>::new());
    assert_eq!(
        report.sources,
        vec![SourceEvidence {
            path: "/fixtures/vulnerable/uv.lock".to_string(),
            source_type: "lockfile".to_string(),
            package_count: 2,
        }]
    );
    assert_eq!(report.counts().advisory_records, 4);
    assert_eq!(report.counts().packages, 2);
    let actual: Vec<(&str, Vec<&str>, Vec<&str>)> = report
        .findings
        .iter()
        .map(|finding| {
            (
                finding.advisory_id.as_str(),
                finding.aliases.iter().map(String::as_str).collect(),
                finding.fixed_versions.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        actual,
        vec![
            (
                "PYSEC-2026-1805",
                vec!["CVE-2026-0994", "GHSA-7gcm-g887-7qv7"],
                vec!["5.29.6", "6.33.5"],
            ),
            (
                "PYSEC-2026-1806",
                vec!["CVE-2025-4565", "GHSA-8qvm-5x2c-j2w7"],
                vec!["4.25.8", "5.29.5", "6.31.1"],
            ),
            (
                "GHSA-7gcm-g887-7qv7",
                vec!["CVE-2026-0994", "PYSEC-2026-1805"],
                vec!["6.33.5", "5.29.6"],
            ),
            (
                "GHSA-8qvm-5x2c-j2w7",
                vec!["CVE-2025-4565", "PYSEC-2026-1806"],
                vec!["4.25.8", "5.29.5", "6.31.1"],
            ),
        ]
    );
    assert!(report.findings.iter().all(|finding| {
        finding.package == "protobuf" && finding.version == "4.25.5" && finding.ecosystem == "PyPI"
    }));
}

#[test]
fn replays_clean_fixture_and_requires_package_evidence() {
    let clean = parse(CLEAN);
    assert!(!clean.verification_failed());
    assert_eq!(clean.counts().packages, 1);
    assert!(clean.findings.is_empty());
    for output in ["", "null", "{}", "{\"results\": []}", "{\"results\": []} trailing"] {
        let report = parse(output);
        assert!(report.verification_failed(), "{output}");
        assert!(!report.problems.is_empty(), "{output}");
        assert!(report.findings.is_empty(), "{output}");
    }
    let known = parse_osv_json("", &strings(&["scanner provisioning unavailable"]));
    assert_eq!(known.problems, strings(&["scanner provisioning unavailable"]));
    assert_eq!(known.counts().verification_failures, 1);
}

#[test]
fn malformed_identity_preserves_valid_sibling_findings() {
    for (field, value) in [
        ("name", Value::Null),
        ("name", json!(" ")),
        ("name", json!("package\nname")),
        ("version", Value::Null),
        ("ecosystem", Value::Null),
    ] {
        let valid = native_package();
        let mut broken = valid.clone();
        broken["package"][field] = value;
        let report = parse(&native_output(vec![broken, valid]));
        assert!(report.verification_failed());
        assert_eq!(report.findings.len(), 4);
        assert_eq!(report.findings[0].package, "protobuf");
    }
}

#[test]
fn configuration_and_group_extensions_are_incomplete_but_keep_advisories() {
    for extension in [
        json!({"coverage": "partial"}),
        json!({"experimental_config": {"licenses": {"summary": true, "allowlist": null}}}),
        json!({"experimental_config": {"licenses": {"summary": 0, "allowlist": null}}}),
    ] {
        let mut document: Value = serde_json::from_str(&native_output(vec![native_package()])).unwrap();
        document
            .as_object_mut()
            .unwrap()
            .extend(extension.as_object().unwrap().clone());
        let report = parse(&document.to_string());
        assert!(report.verification_failed());
        assert_eq!(report.findings.len(), 4);
    }
    for groups in [
        Value::Null,
        json!([{"ids": []}]),
        json!([{"ids": ["PYSEC-2026-1805"], "experimental_analysis": {}}]),
    ] {
        let mut package = native_package();
        package["groups"] = groups;
        let report = parse(&native_output(vec![package]));
        assert!(report.verification_failed());
        assert_eq!(report.findings.len(), 4);
    }
}

#[test]
fn invalid_advisory_metadata_keeps_valid_identifier() {
    for metadata in [
        json!({"aliases": null}),
        json!({"affected": {}}),
        json!({"ignored": true}),
    ] {
        let mut package = native_package();
        let mut advisory = json!({"id": "PYSEC-2026-1805"});
        advisory
            .as_object_mut()
            .unwrap()
            .extend(metadata.as_object().unwrap().clone());
        package["vulnerabilities"] = json!([advisory]);
        package.as_object_mut().unwrap().remove("groups");
        let report = parse(&native_output(vec![package]));
        assert!(report.verification_failed());
        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.findings[0].advisory_id, "PYSEC-2026-1805");
    }
}

#[test]
fn invalid_sources_and_advisory_siblings_do_not_discard_valid_findings() {
    let mut package = native_package();
    package["vulnerabilities"] = json!([null, {"id": ""}, {"id": "PYSEC-2026-1805"}]);
    package.as_object_mut().unwrap().remove("groups");
    let source = json!({
        "source": {"path": "/fixtures/uv.lock", "type": "lockfile"},
        "packages": [package],
    });
    let report = parse(&json!({"results": [null, source]}).to_string());
    assert!(report.verification_failed());
    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].advisory_id, "PYSEC-2026-1805");
}

#[test]
fn native_groups_must_reference_reported_advisories() {
    let mut package = native_package();
    package.as_object_mut().unwrap().remove("vulnerabilities");
    let report = parse(&native_output(vec![package]));
    assert_eq!(
        report.problems,
        strings(&["native groups refer to unreported advisories"])
    );
    assert!(report.findings.is_empty());
}

#[test]
fn invalid_alias_siblings_keep_valid_aliases() {
    let mut package = native_package();
    package["vulnerabilities"] = json!([{
        "id": "PYSEC-2026-1805",
        "aliases": [null, "CVE-2026-0994"],
    }]);
    package.as_object_mut().unwrap().remove("groups");
    let output = native_output(vec![package]).replace("\"CVE-2026-0994\"", "\"CVE-2026-0994\",\"\\ud800\"");
    let report = parse(&output);
    assert!(report.verification_failed());
    assert_eq!(report.findings[0].aliases, strings(&["CVE-2026-0994"]));
}

#[test]
fn duplicate_nonfinite_and_oversized_json_are_explicit_failures() {
    let duplicate = VULNERABLE.replacen(
        "\"id\": \"PYSEC-2026-1805\"",
        "\"id\": \"PYSEC-2026-1805\", \"id\": \"PYSEC-2026-1805\"",
        1,
    );
    let report = parse(&duplicate);
    assert_eq!(
        report.problems,
        strings(&[
            "native JSON has duplicate fields",
            "native output has no package evidence",
        ])
    );
    let nonfinite = VULNERABLE.replacen(
        "\"id\": \"PYSEC-2026-1805\"",
        "\"id\": \"PYSEC-2026-1805\", \"database_specific\": {\"score\": NaN}",
        1,
    );
    assert_eq!(
        parse(&nonfinite).problems,
        strings(&[
            "native JSON has a nonfinite number",
            "native output has no package evidence",
        ])
    );
    let exact = format!("{CLEAN}{}", " ".repeat(8 * 1024 * 1024 - CLEAN.len()));
    assert!(!parse(&exact).verification_failed());
    let oversized = parse(&(exact + " "));
    assert_eq!(
        oversized.problems,
        strings(&[
            "native JSON exceeds the size limit",
            "native output has no package evidence",
        ])
    );
}

#[test]
fn unrepresentable_json_is_incomplete() {
    for output in [format!("{{\"results\": {}}}", "1".repeat(5000)), "[".repeat(1100)] {
        assert_eq!(
            parse(&output).problems,
            strings(&["invalid native JSON", "native output has no package evidence"])
        );
    }
}

#[test]
fn fixed_releases_match_exact_package_and_ignore_git_and_duplicates() {
    let interval = json!({
        "type": "ECOSYSTEM",
        "events": [{"introduced": "0"}, {"fixed": "4.25.8"}],
    });
    let identity = json!({"name": "protobuf", "ecosystem": "PyPI"});
    let mut package = native_package();
    package["vulnerabilities"] = json!([{
        "id": "PYSEC-2026-1806",
        "affected": [
            {"package": {"name": "other", "ecosystem": "PyPI"}, "ranges": [interval.clone()]},
            {"package": {"name": "protobuf", "ecosystem": "npm"}, "ranges": [interval.clone()]},
            {"package": identity.clone(), "ranges": [{"type": "GIT", "events": [{"fixed": "abc123"}]}]},
            {"package": identity, "ranges": [interval.clone(), interval]},
        ],
    }]);
    package.as_object_mut().unwrap().remove("groups");
    let report = parse(&native_output(vec![package]));
    assert_eq!(report.problems, Vec::<String>::new());
    assert_eq!(report.findings[0].fixed_versions, strings(&["4.25.8"]));
}

#[test]
fn text_rendering_groups_sources_versions_and_caps_only_finding_lines() {
    let first = finding("first/uv.lock", "protobuf", "1.0", "OSV-2026-1", &[]);
    let second = finding("second/uv.lock", "protobuf", "1.0", "OSV-2026-2", &["1.1"]);
    let changed = finding("first/uv.lock", "protobuf", "2.0", "OSV-2026-3", &["2.1"]);
    let report = AuditReport::new(
        vec![first.clone(), second, changed, first],
        vec![
            SourceEvidence {
                path: "first/uv.lock".to_string(),
                source_type: "lockfile".to_string(),
                package_count: 2,
            },
            SourceEvidence {
                path: "second/uv.lock".to_string(),
                source_type: "lockfile".to_string(),
                package_count: 1,
            },
        ],
        strings(&["coverage incomplete"]),
    );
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
        vec![SourceEvidence {
            path: "uv.lock".to_string(),
            source_type: "lockfile".to_string(),
            package_count: 1,
        }],
        Vec::new(),
    );
    let output = render_json(&report, Some(1));
    let document: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(document["summary"]["advisory_records"], 2);
    assert_eq!(document["summary"]["omitted"], 1);
    assert_eq!(document["findings"].as_array().unwrap().len(), 1);
    assert!(output.contains("CVE-\\u00e9-\\ud83d\\ude00"));
    assert!(output.find("\"scope\"").unwrap() < output.find("\"verification_status\"").unwrap());
    assert!(output.find("\"verification_status\"").unwrap() < output.find("\"summary\"").unwrap());
}

#[test]
fn scanner_evidence_contradictions_are_verification_problems() {
    let report = parse(CLEAN);
    let result = ScannerResult {
        stdout: CLEAN.to_string(),
        returncode: Some(1),
        problem: None,
        target_path: Some("/fixtures/clean/uv.lock".to_string()),
        extracted_packages: Some(1),
    };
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
}

#[test]
fn scanner_evaluation_preserves_cli_exit_code_precedence() {
    let clean = ScannerResult {
        stdout: CLEAN.to_string(),
        returncode: Some(0),
        problem: None,
        target_path: Some("/fixtures/clean/uv.lock".to_string()),
        extracted_packages: Some(1),
    };
    assert_eq!(audit_exit_code(&evaluate_scanner(&clean)), 0);
    let vulnerable = ScannerResult {
        stdout: VULNERABLE.to_string(),
        returncode: Some(1),
        target_path: Some("/fixtures/vulnerable/uv.lock".to_string()),
        extracted_packages: Some(2),
        ..clean.clone()
    };
    assert_eq!(audit_exit_code(&evaluate_scanner(&vulnerable)), 1);
    let incomplete = ScannerResult {
        returncode: Some(0),
        ..vulnerable
    };
    assert_eq!(audit_exit_code(&evaluate_scanner(&incomplete)), 3);
}
