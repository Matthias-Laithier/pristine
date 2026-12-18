use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufWriter, Write as _};
use std::path::Path;

use rustc_hash::FxHashMap;

use crate::catalog::check_listing::{matches_selector, select_entries};
use crate::cli::architecture::CliOutput;
use crate::cli::rendering::{render_text, write_json};
use crate::files::path_roles::is_test_path;
use crate::reports::findings::{Finding, FindingKind, Severity};
use crate::reports::report::Report;
use crate::reports::triage::DependencyEdge;
use crate::syntax::{FunctionSpan, Language, ParsedFile};

pub type LineRanges = BTreeMap<String, Option<BTreeSet<u32>>>;

const WHOLE_FILE_DIFF_CHECKS: &[&str] = &[
    "STR-1", "STR-7", "STR-9", "STR-12", "STR-15", "STR-19", "SAFE-12", "TEST-9", "DEP-3", "DEP-6", "DEP-7", "DEP-8",
    "DEP-9", "DEP-10", "DEP-12", "DEP-13", "DEP-14", "DEP-15",
];
const FUNCTION_ANCHORED_CHECKS: &[&str] = &["STR-2", "STR-3", "TEST-7"];

pub const EXIT_CLEAN: i32 = 0;
pub const EXIT_ERRORS_FOUND: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_INCOMPLETE_VERIFICATION: i32 = 3;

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
    let mut output = BufWriter::new(std::io::stdout().lock());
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
    let mut output = BufWriter::new(std::io::stdout().lock());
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
    if u32::try_from(finding.line).is_ok_and(|line| allowed.contains(&line))
        || WHOLE_FILE_DIFF_CHECKS.contains(&finding.check_id.as_str())
    {
        return true;
    }
    FUNCTION_ANCHORED_CHECKS.contains(&finding.check_id.as_str())
        && cached_spans(spans, &finding.path)
            .iter()
            .any(|span| span_covers(span, finding) && touches_allowed_line(span, allowed))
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

fn span_covers(span: &FunctionSpan, finding: &Finding) -> bool {
    if finding.check_id == "STR-3" {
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
