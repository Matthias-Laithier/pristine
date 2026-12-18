use serde_json::{Value, json};

use crate::audit::models::{AuditReport, DependencyFinding, SourceEvidence};
use crate::audit::osv_parser::{parse, parse_osv_json};

#[path = "parse_tests.rs"]
mod parse;
#[path = "render_tests.rs"]
mod render;
#[path = "validation_tests.rs"]
mod validation;

const VULNERABLE: &str = include_str!("../../../../tests/fixtures/audit/vulnerable.json");
const CLEAN: &str = include_str!("../../../../tests/fixtures/audit/clean.json");
const EXPECTED_CONTEXTS: &[(&str, &[&str], &[&str])] = &[
    (
        "PYSEC-2026-1805",
        &["CVE-2026-0994", "GHSA-7gcm-g887-7qv7"],
        &["5.29.6", "6.33.5"],
    ),
    (
        "PYSEC-2026-1806",
        &["CVE-2025-4565", "GHSA-8qvm-5x2c-j2w7"],
        &["4.25.8", "5.29.5", "6.31.1"],
    ),
    (
        "GHSA-7gcm-g887-7qv7",
        &["CVE-2026-0994", "PYSEC-2026-1805"],
        &["6.33.5", "5.29.6"],
    ),
    (
        "GHSA-8qvm-5x2c-j2w7",
        &["CVE-2025-4565", "PYSEC-2026-1806"],
        &["4.25.8", "5.29.5", "6.31.1"],
    ),
];

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

fn source(path: &str, package_count: usize) -> SourceEvidence {
    SourceEvidence {
        path: path.to_string(),
        source_type: "lockfile".to_string(),
        package_count,
    }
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

fn assert_problems(report: &AuditReport, expected: &[&str]) {
    assert_eq!(report.problems, strings(expected));
}

fn extend(value: &mut Value, extension: Value) {
    value
        .as_object_mut()
        .unwrap()
        .extend(extension.as_object().unwrap().clone());
}

fn remove_field(value: &mut Value, field: &str) {
    value.as_object_mut().unwrap().remove(field);
}
