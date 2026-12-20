use std::fmt::Write as _;

use serde::Serialize;

use crate::audit::models::{AuditReport, DependencyFinding, SourceEvidence};
use crate::audit::osv_parser::parse_osv_json;
use crate::services::osv_scanner::ScannerResult;

pub use super::text::{TEXT_SCOPE, render_text};

pub const SCOPE: &str = "Native-extracted PyPI package/version known-advisory matches only; no installed-dependency, package-origin, full-project, or exploitability assurance. Fixed versions are contextual advisory releases, not upgrade recommendations.";
pub const NEXT_STEP: &str = "Assess advisory findings and resolve verification gaps within the stated audit scope.";

#[derive(Serialize)]
struct JsonSummary {
    advisory_records: usize,
    packages: usize,
    sources: usize,
    verification_failures: usize,
    omitted: usize,
}

#[derive(Serialize)]
struct JsonDocument<'a> {
    scope: &'static str,
    verification_status: &'static str,
    summary: JsonSummary,
    findings: &'a [DependencyFinding],
    sources: &'a [SourceEvidence],
    problems: &'a [String],
    next_step: &'static str,
}

fn push_ascii(output: &mut String, character: char, in_string: bool, escaped: bool) -> (bool, bool) {
    if in_string && !escaped && !character.is_ascii() {
        let mut buffer = [0u16; 2];
        for unit in character.encode_utf16(&mut buffer) {
            let _ = write!(output, "\\u{unit:04x}");
        }
        return (in_string, escaped);
    }
    output.push(character);
    match (in_string, escaped, character) {
        (false, _, '"') => (true, escaped),
        (true, true, _) => (true, false),
        (true, false, '\\') => (true, true),
        (true, false, '"') => (false, false),
        _ => (in_string, escaped),
    }
}

fn ascii_json<T: Serialize>(value: &T) -> Result<String, serde_json::Error> {
    let json = serde_json::to_string_pretty(value)?;
    let mut output = String::with_capacity(json.len());
    let mut in_string = false;
    let mut escaped = false;
    for character in json.chars() {
        (in_string, escaped) = push_ascii(&mut output, character, in_string, escaped);
    }
    Ok(output)
}

pub fn render_json(report: &AuditReport, limit: Option<usize>) -> Result<String, serde_json::Error> {
    let stop = limit.unwrap_or(report.findings.len()).min(report.findings.len());
    let counts = report.counts();
    let document = JsonDocument {
        scope: SCOPE,
        verification_status: report.verification_status(),
        summary: JsonSummary {
            advisory_records: counts.advisory_records,
            packages: counts.packages,
            sources: counts.sources,
            verification_failures: counts.verification_failures,
            omitted: report.findings.len() - stop,
        },
        findings: &report.findings[..stop],
        sources: &report.sources,
        problems: &report.problems,
        next_step: NEXT_STEP,
    };
    ascii_json(&document)
}

pub fn audit_evidence_problems(result: &ScannerResult, report: &AuditReport) -> Vec<String> {
    let mut problems = report.problems.clone();
    let target_matches = result.target_path.is_some()
        && report.sources.len() == 1
        && report.sources[0].path == result.target_path.as_deref().unwrap_or_default()
        && report.sources[0].source_type == "lockfile";
    if !target_matches && (result.target_path.is_some() || result.problem.is_none()) {
        problems.push("native source evidence does not match the requested lockfile".to_string());
    }
    if result.problem.is_none() && result.extracted_packages != Some(report.counts().packages) {
        problems.push("native extraction count contradicts its package evidence".to_string());
    }
    if (result.returncode == Some(0) && !report.findings.is_empty())
        || (result.returncode == Some(1) && report.findings.is_empty())
    {
        problems.push("OSV-Scanner exit status contradicts its advisory findings".to_string());
    }
    problems
}

pub fn evaluate_scanner(result: &ScannerResult) -> AuditReport {
    let initial = result.problem.iter().cloned().collect::<Vec<String>>();
    let report = parse_osv_json(&result.stdout, &initial);
    let problems = audit_evidence_problems(result, &report);
    AuditReport::new(report.findings, report.sources, problems)
}

pub fn audit_exit_code(report: &AuditReport) -> i32 {
    if report.verification_failed() {
        3
    } else if report.findings.is_empty() {
        0
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::ascii_json;
    use serde::{Serialize, Serializer};

    struct FailingSerialize;

    impl Serialize for FailingSerialize {
        fn serialize<S: Serializer>(&self, _serializer: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("serialization failure"))
        }
    }

    #[test]
    fn ascii_json_propagates_serialization_errors() {
        let error = ascii_json(&FailingSerialize).unwrap_err();
        assert!(error.to_string().contains("serialization failure"));
    }
}
