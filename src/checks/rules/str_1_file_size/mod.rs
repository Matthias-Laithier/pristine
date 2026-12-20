#[cfg(test)]
mod tests;

use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;

pub const CHECK: FileCheck = FileCheck {
    check_id: "STR-1",
    anchor: FindingScope::File,
    title: "File Size",
    summary: "Code file length in lines, all lines counted (hard limit 200).",
    languages: CheckLanguages::All,
    run: check_file_size,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::generated("src/oversized.rs", oversized_file));

const FILE_LINE_LIMIT: usize = 200;

fn check_file_size(parsed: &ParsedFile) -> Vec<Finding> {
    let line_count = parsed.line_count();
    if line_count <= FILE_LINE_LIMIT {
        return Vec::new();
    }
    let message = format!(
        "file has {line_count} lines (hard limit {FILE_LINE_LIMIT}); split along cohesive responsibilities with small \
         interfaces — do NOT compress formatting, strip blank lines, or slice into vague '_helpers'/'_part2' files"
    );
    vec![Finding::code(&parsed.path, 1, "STR-1", Severity::Error, message)]
}

#[cfg(test)]
fn oversized_file() -> String {
    (0..205).map(|index| format!("fn step_{index}() {{}}\n")).collect()
}
