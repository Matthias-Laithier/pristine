use crate::reports::report::Report;
use crate::reports::triage::{DependencyEdge, ranked_groups};

pub mod document;
pub mod format;
pub mod text;

pub use format::counted;
pub use text::render_text;

use document::json_document;

pub const NEXT_STEP: &str = "Resolve errors and verification gaps. Warnings need judgment. A clean scan establishes only the patterns listed by pristine checks.";

pub fn write_json<W: std::io::Write>(
    mut writer: W,
    report: &Report,
    limit: Option<usize>,
    context: bool,
    triage_order: &str,
    edges: Option<&[DependencyEdge]>,
) -> std::io::Result<()> {
    let ranked = ranked_groups(&report.findings, edges, triage_order);
    let document = json_document(report, &ranked, limit, context, NEXT_STEP);
    serde_json::to_writer_pretty(&mut writer, &document).map_err(serialize_failure)
}

pub fn render_json(
    report: &Report,
    limit: Option<usize>,
    context: bool,
    triage_order: &str,
    edges: Option<&[DependencyEdge]>,
) -> String {
    let mut buffer = Vec::new();
    if write_json(&mut buffer, report, limit, context, triage_order, edges).is_err() {
        buffer.clear();
        buffer.extend_from_slice(b"{}");
    }
    String::from_utf8(buffer).unwrap_or_else(|_| "{}".to_string())
}

fn serialize_failure(error: serde_json::Error) -> std::io::Error {
    match error.io_error_kind() {
        Some(kind) => std::io::Error::new(kind, error),
        None => std::io::Error::new(std::io::ErrorKind::InvalidData, error),
    }
}
