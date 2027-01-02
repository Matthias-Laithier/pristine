use std::io::{BufWriter, Write as _};

use crate::cli::architecture::CliOutput;
pub use crate::cli::diff_filter::{LineRanges, filter_by_diff_lines};
use crate::cli::rendering::{write_json, write_text};
use crate::reports::report::Report;
use crate::reports::triage::DependencyEdge;

pub const EXIT_CLEAN: i32 = 0;
pub const EXIT_ERRORS_FOUND: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_INCOMPLETE_VERIFICATION: i32 = 3;
const STDOUT_BUFFER_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy)]
pub struct RenderOptions<'a> {
    pub json: bool,
    pub max: Option<usize>,
    pub context: bool,
    pub triage: &'a str,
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
    let mut output = BufWriter::with_capacity(STDOUT_BUFFER_BYTES, std::io::stdout().lock());
    let _ = if options.json {
        write_json(
            &mut output,
            &report,
            options.max,
            options.context,
            options.triage,
            options.edges,
        )
    } else {
        write_text(
            &mut output,
            &report,
            options.max,
            options.context,
            options.triage,
            options.edges,
        )
    };
    let _ = writeln!(output);
    let _ = output.flush();
    report_exit_code(&report)
}

fn report_exit_code(report: &Report) -> i32 {
    let ver = report.verification_failed();
    let err = !report.findings.is_empty();
    exit_code(ver, err)
}
