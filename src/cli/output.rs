use std::io::{BufWriter, Write as _};

use crate::catalog::check_listing::{matches_selector, select_entries};
use crate::cli::architecture::CliOutput;
pub use crate::cli::diff_filter::{LineRanges, filter_by_diff_lines};
use crate::cli::rendering::{write_json, write_text};
use crate::reports::findings::{FindingKind, Severity};
use crate::reports::report::Report;
use crate::reports::triage::DependencyEdge;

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
    let unknown = if selectors.is_empty() {
        Vec::new()
    } else {
        select_entries(selectors).1
    };
    if !unknown.is_empty() {
        eprintln!("pristine: unknown check selector: {}", unknown.join(", "));
    }
    unknown.is_empty()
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
    let _ = if options.json {
        write_json(
            &mut output,
            &filtered,
            options.max,
            options.context,
            options.triage,
            options.edges,
        )
    } else {
        write_text(
            &mut output,
            &filtered,
            options.max,
            options.context,
            options.triage,
            options.edges,
        )
    };
    let _ = writeln!(output);
    let _ = output.flush();
    report_exit_code(&filtered, options.fail_on_warning)
}

fn report_exit_code(report: &Report, fail_on_warning: bool) -> i32 {
    let (mut ver, mut err) = (report.unchecked_failures() > 0, false);
    for finding in &report.findings {
        ver |= finding.kind == FindingKind::Verification;
        err |= finding.severity == Severity::Error || (fail_on_warning && finding.severity == Severity::Warning);
        if ver && err {
            break;
        }
    }
    exit_code(ver, err)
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
