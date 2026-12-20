use super::*;

fn replace_id(replacement: &str) -> String {
    VULNERABLE.replacen("\"id\": \"PYSEC-2026-1805\"", replacement, 1)
}

fn assert_json_problem(output: &str, message: &str) {
    assert_problems(&parse(output), &[message, "native output has no package evidence"]);
}

#[test]
fn configuration_and_group_extensions_are_incomplete_but_keep_advisories() {
    for extension in [
        json!({"coverage": "partial"}),
        json!({"experimental_config": {"licenses": {"summary": true, "allowlist": null}}}),
        json!({"experimental_config": {"licenses": {"summary": 0, "allowlist": null}}}),
    ] {
        let mut document: Value = serde_json::from_str(&native_output(vec![native_package()])).unwrap();
        extend(&mut document, extension);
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
        extend(&mut advisory, metadata);
        package["vulnerabilities"] = json!([advisory]);
        remove_field(&mut package, "groups");
        let report = parse(&native_output(vec![package]));
        assert!(report.verification_failed());
        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.findings[0].advisory_id, "PYSEC-2026-1805");
    }
}

#[test]
fn invalid_sources_and_groups_preserve_valid_findings() {
    let mut package = native_package();
    package["vulnerabilities"] = json!([null, {"id": ""}, {"id": "PYSEC-2026-1805"}]);
    remove_field(&mut package, "groups");
    let source = json!({
        "source": {"path": "/fixtures/uv.lock", "type": "lockfile"},
        "packages": [package],
    });
    let report = parse(&json!({"results": [null, source]}).to_string());
    assert!(report.verification_failed());
    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].advisory_id, "PYSEC-2026-1805");
    let mut package = native_package();
    remove_field(&mut package, "vulnerabilities");
    let report = parse(&native_output(vec![package]));
    assert_problems(&report, &["native groups refer to unreported advisories"]);
    assert!(report.findings.is_empty());
}

#[test]
fn invalid_alias_siblings_keep_valid_aliases() {
    let mut package = native_package();
    package["vulnerabilities"] = json!([{
        "id": "PYSEC-2026-1805",
        "aliases": [null, "CVE-2026-0994"],
    }]);
    remove_field(&mut package, "groups");
    let output = native_output(vec![package]).replace("\"CVE-2026-0994\"", "\"CVE-2026-0994\",\"\\ud800\"");
    let report = parse(&output);
    assert!(report.verification_failed());
    assert_eq!(report.findings[0].aliases, strings(&["CVE-2026-0994"]));
}

#[test]
fn lone_surrogate_sanitization_preserves_multibyte_utf8() {
    let mut package = native_package();
    package["vulnerabilities"] = json!([{
        "id": "PYSEC-2026-1805",
        "aliases": ["CVE-é-😀"],
    }]);
    remove_field(&mut package, "groups");
    let output = native_output(vec![package]).replace("\"CVE-é-😀\"", "\"CVE-é-😀\",\"\\ud800\"");
    let report = parse(&output);
    assert!(report.verification_failed());
    assert_eq!(report.findings[0].aliases, strings(&["CVE-é-😀"]));
}

#[test]
fn invalid_json_is_an_explicit_failure() {
    let duplicate = replace_id("\"id\": \"PYSEC-2026-1805\", \"id\": \"PYSEC-2026-1805\"");
    assert_json_problem(&duplicate, "native JSON has duplicate fields");
    let nonfinite = replace_id("\"id\": \"PYSEC-2026-1805\", \"database_specific\": {\"score\": NaN}");
    assert_json_problem(&nonfinite, "native JSON has a nonfinite number");
    let exact = format!("{CLEAN}{}", " ".repeat(8 * 1024 * 1024 - CLEAN.len()));
    assert!(!parse(&exact).verification_failed());
    assert_json_problem(&(exact + " "), "native JSON exceeds the size limit");
}
