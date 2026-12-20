use super::*;

#[test]
fn replays_vulnerable_fixture_with_identity_aliases_and_fixed_context() {
    let report = parse(VULNERABLE);
    assert!(!report.verification_failed());
    assert_problems(&report, &[]);
    assert_eq!(report.sources, vec![source("/fixtures/vulnerable/uv.lock", 2)]);
    assert_eq!(report.counts().advisory_records, 4);
    assert_eq!(report.counts().packages, 2);
    assert_eq!(report.findings.len(), EXPECTED_CONTEXTS.len());
    for (finding, &(identifier, aliases, fixed)) in report.findings.iter().zip(EXPECTED_CONTEXTS) {
        assert_eq!(finding.advisory_id, identifier);
        assert_eq!(
            finding.aliases.iter().map(String::as_str).collect::<Vec<_>>(),
            aliases.to_vec()
        );
        assert_eq!(
            finding.fixed_versions.iter().map(String::as_str).collect::<Vec<_>>(),
            fixed.to_vec()
        );
    }
    assert!(report.findings.iter().all(|finding| {
        finding.package == "protobuf" && finding.version == "4.25.5" && finding.ecosystem == "PyPI"
    }));
}

#[test]
fn clean_fixtures_and_invalid_json_require_package_evidence() {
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
    for output in [format!("{{\"results\": {}}}", "1".repeat(5000)), "[".repeat(1100)] {
        assert_problems(
            &parse(&output),
            &["invalid native JSON", "native output has no package evidence"],
        );
    }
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
    remove_field(&mut package, "groups");
    let report = parse(&native_output(vec![package]));
    assert_problems(&report, &[]);
    assert_eq!(report.findings[0].fixed_versions, strings(&["4.25.8"]));
}
