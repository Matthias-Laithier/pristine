use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufWriter, Write as _};
use std::path::Path;

use rustc_hash::FxHashMap;

use crate::catalog::check_listing::{finding_scope, matches_selector, select_entries};
use crate::checks::definitions::FindingScope;
use crate::cli::architecture::CliOutput;
use crate::cli::rendering::{render_text, write_json};
use crate::files::path_roles::is_test_path;
use crate::reports::findings::{Finding, FindingKind, Severity};
use crate::reports::report::Report;
use crate::reports::triage::DependencyEdge;
use crate::syntax::{FunctionSpan, Language, ParsedFile};

pub type LineRanges = BTreeMap<String, Option<BTreeSet<u32>>>;

pub const EXIT_CLEAN: i32 = 0;
pub const EXIT_ERRORS_FOUND: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_INCOMPLETE_VERIFICATION: i32 = 3;
const STDOUT_BUFFER_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy)]
pub struct RenderOptions<'a> {
    pub only: &'a [String],
    pub json: bool,
    pub max: Option<usize>,
    pub context: bool,
    pub triage: &'a str,
    pub fail_on_warning: bool,
    pub edges: Option<&'a [DependencyEdge]>,
}

pub fn exit_code(verification_failed: bool, has_errors: bool) -> i32 {
    if verification_failed {
        EXIT_INCOMPLETE_VERIFICATION
    } else if has_errors {
        EXIT_ERRORS_FOUND
    } else {
        EXIT_CLEAN
    }
}

pub fn validate_selectors(selectors: &[String]) -> bool {
    if selectors.is_empty() {
        return true;
    }
    let (_, unknown) = select_entries(selectors);
    if unknown.is_empty() {
        return true;
    }
    eprintln!("pristine: unknown check selector: {}", unknown.join(", "));
    false
}

pub fn print_rendered(rendered: &str) {
    let mut output = BufWriter::with_capacity(STDOUT_BUFFER_BYTES, std::io::stdout().lock());
    let _ = writeln!(output, "{rendered}");
    let _ = output.flush();
}

pub fn emit_cli_output(out: CliOutput) -> i32 {
    if !out.stdout.is_empty() {
        print!("{}", out.stdout);
    }
    if !out.stderr.is_empty() {
        eprint!("{}", out.stderr);
    }
    out.exit_code
}

pub fn print_report(report: Report, options: RenderOptions<'_>) -> i32 {
    let filtered = filter_by_selectors(report, options.only);
    let mut output = BufWriter::with_capacity(STDOUT_BUFFER_BYTES, std::io::stdout().lock());
    if options.json {
        let _ = write_json(
            &mut output,
            &filtered,
            options.max,
            options.context,
            options.triage,
            options.edges,
        );
        let _ = writeln!(output);
    } else {
        let rendered = render_text(&filtered, options.max, options.context, options.triage, options.edges);
        let _ = writeln!(output, "{rendered}");
    }
    let _ = output.flush();
    let has_error =
        filtered.count(Severity::Error) > 0 || (options.fail_on_warning && filtered.count(Severity::Warning) > 0);
    exit_code(filtered.verification_failed(), has_error)
}

pub fn filter_by_diff_lines(mut report: Report, line_ranges: &LineRanges) -> Report {
    let mut spans: FxHashMap<String, Vec<FunctionSpan>> = FxHashMap::default();
    report
        .findings
        .retain(|finding| keep_diff_finding(finding, line_ranges, &mut spans));
    report
}

fn filter_by_selectors(report: Report, selectors: &[String]) -> Report {
    if selectors.is_empty() {
        return report;
    }
    let mut filtered = report;
    filtered.findings.retain(|finding| {
        finding.kind == FindingKind::Verification
            || selectors
                .iter()
                .any(|selector| matches_selector(&finding.check_id, selector))
    });
    filtered
}

fn keep_diff_finding(
    finding: &Finding,
    line_ranges: &LineRanges,
    spans: &mut FxHashMap<String, Vec<FunctionSpan>>,
) -> bool {
    if finding.kind == FindingKind::Verification {
        return true;
    }
    let Some(allowed) = line_ranges.get(&finding.path) else {
        return false;
    };
    let Some(allowed) = allowed else {
        return true;
    };
    if u32::try_from(finding.line).is_ok_and(|line| allowed.contains(&line)) {
        return true;
    }
    match finding_scope(&finding.check_id) {
        FindingScope::Line | FindingScope::FileOnFirstLine => false,
        FindingScope::File | FindingScope::FileWithLine => true,
        scope @ (FindingScope::Function | FindingScope::EnclosingFunction) => cached_spans(spans, &finding.path)
            .iter()
            .any(|span| span_covers(span, finding, scope) && touches_allowed_line(span, allowed)),
    }
}

fn cached_spans<'a>(spans: &'a mut FxHashMap<String, Vec<FunctionSpan>>, path: &str) -> &'a [FunctionSpan] {
    spans.entry(path.to_string()).or_insert_with(|| function_spans(path))
}

fn function_spans(path: &str) -> Vec<FunctionSpan> {
    let file = Path::new(path);
    let (Some(language), Ok(bytes)) = (Language::from_path(file), std::fs::read(file)) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes).into_owned();
    ParsedFile::parse(path.to_string(), language, text, is_test_path(file))
        .map(|parsed| parsed.functions())
        .unwrap_or_default()
}

fn span_covers(span: &FunctionSpan, finding: &Finding, scope: FindingScope) -> bool {
    if scope == FindingScope::EnclosingFunction {
        span.start_line <= finding.line && finding.line <= span.end_line
    } else {
        span.start_line == finding.line
    }
}

fn touches_allowed_line(span: &FunctionSpan, allowed: &BTreeSet<u32>) -> bool {
    allowed
        .iter()
        .any(|&line| span.start_line <= line as usize && line as usize <= span.end_line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_lines_respect_finding_anchors() {
        let path = "app.rs";
        let lines = LineRanges::from([(path.into(), Some(BTreeSet::from([5])))]);
        let span = FunctionSpan {
            name: "app".into(),
            start_line: 2,
            end_line: 7,
        };
        let mut spans = FxHashMap::default();
        spans.insert(path.into(), vec![span]);
        let mut keep = |id, line| {
            let finding = Finding::code(path, line, id, Severity::Error, "example");
            keep_diff_finding(&finding, &lines, &mut spans)
        };
        assert!(keep("STR-1", 1) && keep("DEP-14", 1));
        assert!(keep("STR-2", 2) && !keep("STR-2", 3));
        assert!(keep("STR-3", 3) && !keep("STR-3", 8));
        assert!(keep("STR-4", 5) && !keep("STR-4", 2));
        let gap = Finding::verification("other.rs", 1, "DEP-3", Severity::Warning, "gap");
        assert!(keep_diff_finding(&gap, &lines, &mut spans));
    }
}
