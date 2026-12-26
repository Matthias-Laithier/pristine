use crate::reports::report::Report;
use crate::reports::triage::{DependencyEdge, RankedGroups, ranked_groups};

#[cfg(test)]
#[path = "document_tests.rs"]
pub mod document;
pub mod format;
mod json_encode;
mod json_escape;
mod json_writer;
pub mod text;

pub use format::counted;
pub use text::{render_text, write_text};

use json_encode::JsonParts;
use json_writer::{build_parallel_json_parts, write_findings, write_footer, write_header};

pub const NEXT_STEP: &str = "Resolve errors and verification gaps. Warnings need judgment. A clean scan establishes only the patterns listed by pristine checks.";
const PARALLEL_FINDINGS_THRESHOLD: usize = 2_000;

fn footer_capacity(report: &Report, ranked_slices: usize) -> usize {
    ranked_slices
        .saturating_mul(240)
        .saturating_add(report.unsupported.len().saturating_mul(48))
        .saturating_add(2048)
}

fn build_json_parts(report: &Report, ranked: &RankedGroups<'_>, limit: Option<usize>, context: bool) -> JsonParts {
    let stop = limit.map_or(report.findings.len(), |max| max.min(report.findings.len()));
    let footer_cap = footer_capacity(report, ranked.slices.len());
    if !context && stop > PARALLEL_FINDINGS_THRESHOLD {
        return build_parallel_json_parts(report, ranked, stop, footer_cap);
    }
    let mut out = Vec::with_capacity(stop.saturating_mul(320).saturating_add(footer_cap));
    write_header(&mut out, report, ranked, stop);
    write_findings(&mut out, ranked, stop, context);
    write_footer(&mut out, report, ranked);
    JsonParts {
        header: out,
        finding_chunks: Vec::new(),
        footer: Vec::new(),
    }
}

pub fn write_json<W: std::io::Write>(
    mut writer: W,
    report: &Report,
    limit: Option<usize>,
    context: bool,
    triage_order: &str,
    edges: Option<&[DependencyEdge]>,
) -> std::io::Result<()> {
    let ranked = ranked_groups(&report.findings, edges, triage_order);
    let parts = build_json_parts(report, &ranked, limit, context);
    writer.write_all(&parts.header)?;
    for chunk in &parts.finding_chunks {
        writer.write_all(chunk)?;
    }
    writer.write_all(&parts.footer)
}

pub fn render_json(
    report: &Report,
    limit: Option<usize>,
    context: bool,
    triage_order: &str,
    edges: Option<&[DependencyEdge]>,
) -> std::io::Result<String> {
    let ranked = ranked_groups(&report.findings, edges, triage_order);
    let buffer = build_json_parts(report, &ranked, limit, context).into_bytes();
    String::from_utf8(buffer).map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::cli::rendering::document::json_document;
    use crate::cli::rendering::format::SnippetCache;
    use crate::reports::findings::{Finding, Severity};
    use crate::services::test_support::TestDirectory;

    fn assert_matches_serde(report: &Report, limit: Option<usize>, context: bool, order: &str) {
        let ranked = ranked_groups(&report.findings, None, order);
        let expected =
            serde_json::to_string_pretty(&json_document(report, &ranked, limit, context, NEXT_STEP)).unwrap();
        let actual = render_json(report, limit, context, order, None).unwrap();
        assert_eq!(actual, expected);
        let mut written = Vec::new();
        write_json(&mut written, report, limit, context, order, None).unwrap();
        assert_eq!(written.as_slice(), expected.as_bytes());
    }

    #[test]
    fn file_anchors_hide_snippets_but_file_wide_line_findings_keep_them() {
        let file = |id, line| format::is_file_finding(&Finding::code("app.rs", line, id, Severity::Warning, "example"));
        assert!(file("STR-1", 1) && file("PROJ-1", 2));
        assert!(!file("DEP-14", 1) && !file("UNKNOWN", 1));
        assert!(file("UNKNOWN", 0));
        for id in ["PROJ-3", "PROJ-4"] {
            assert!(file(id, 1) && !file(id, 2));
        }
    }

    #[test]
    fn json_writer_matches_serde_byte_for_byte_across_all_shapes() {
        assert_matches_serde(&Report::empty(), None, false, "density");

        let dir = TestDirectory::new("pristine-json-exact");
        let file_a = dir.path().join("a.rs");
        let file_b = dir.path().join("b.rs");
        std::fs::write(&file_a, "fn alpha() {\n    let x = \"hi\";\n}\n").unwrap();
        std::fs::write(&file_b, "fn beta() {}\n").unwrap();
        let path_a = file_a.to_string_lossy().into_owned();
        let path_b = file_b.to_string_lossy().into_owned();

        let full = Report {
            findings: vec![
                Finding::code(&path_a, 2, "SAFE-44", Severity::Error, "first"),
                Finding::verification(&path_a, 1, "VER-1", Severity::Error, "verify gap"),
                Finding::code(&path_b, 1, "STR-2", Severity::Warning, "second"),
            ],
            unchecked: BTreeMap::from([
                ("bad.rs".into(), "parse error".into()),
                ("raw.bin".into(), "unsupported".into()),
            ]),
            skipped: BTreeMap::from([("gen.rs".into(), "generated".into())]),
            checked_files: 2,
            missing: vec!["gone.rs".into(), "also_missing.rs".into()],
            unsupported: BTreeMap::from([("raw.bin".into(), "unsupported".into())]),
        };
        assert_matches_serde(&full, None, true, "density");
        assert_matches_serde(&full, Some(2), true, "density");
        assert_matches_serde(&full, Some(0), false, "density");
    }

    #[test]
    fn json_writer_matches_serde_for_all_escapes_and_utf8() {
        let mut tricky = String::from("quote:\" slash:\\ back:\x08 form:\x0c nl:\n cr:\r tab:\t utf8:café 🚀 ");
        for byte in 0x00u8..=0x7fu8 {
            tricky.push(byte as char);
        }
        let report = Report {
            findings: vec![Finding::code("a\"b\\c\n.rs", 42, "STR-1", Severity::Error, &tricky)],
            unchecked: BTreeMap::from([(tricky.clone(), tricky.clone())]),
            skipped: BTreeMap::from([("skip\t.rs".into(), "why\x00\x1f".into())]),
            checked_files: 1,
            missing: vec![tricky.clone()],
            unsupported: BTreeMap::from([(tricky, "bin".into())]),
        };
        assert_matches_serde(&report, None, false, "density");
    }

    #[test]
    fn parallel_json_writer_matches_serde_byte_for_byte_above_threshold() {
        let mut findings = Vec::with_capacity(3_400);
        for idx in 0..3_400usize {
            let path = format!("pkg_{}/mod_{}.rs", idx % 17, idx % 53);
            let severity = if idx % 3 == 0 {
                Severity::Error
            } else {
                Severity::Warning
            };
            let message = format!("issue #{idx} with \"quote\" and \\slash");
            let finding = if idx % 19 == 0 {
                Finding::verification(&path, (idx % 90) + 1, "VER-1", severity, &message)
            } else {
                Finding::code(&path, (idx % 90) + 1, "STR-2", severity, &message)
            };
            findings.push(finding);
        }
        let report = Report {
            findings,
            unchecked: BTreeMap::from([("bad.rs".into(), "parse error".into())]),
            skipped: BTreeMap::from([("gen.rs".into(), "generated".into())]),
            checked_files: 53,
            missing: vec!["gone.rs".into()],
            unsupported: BTreeMap::from([("raw.bin".into(), "unsupported".into())]),
        };
        assert_matches_serde(&report, None, false, "density");
        assert_matches_serde(&report, Some(2_500), false, "density");
    }

    #[test]
    fn snippet_cache_returns_none_for_missing_file() {
        let mut cache = SnippetCache::default();
        let finding = Finding::code(
            "/nonexistent-pristine-snippet-path.rs",
            1,
            "SAFE-44",
            Severity::Warning,
            "missing file test",
        );
        assert_eq!(cache.for_finding(&finding), None);
    }
}
