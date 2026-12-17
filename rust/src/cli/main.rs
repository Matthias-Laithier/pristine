use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use clap::{ArgAction, Args, Parser, Subcommand};
use rustc_hash::FxHashMap;

use crate::audit::render::{
    audit_exit_code, evaluate_scanner, render_json as render_audit_json, render_text as render_audit_text,
};
use crate::catalog::check_listing::{matches_selector, render_checks_json, render_checks_text, select_entries};
use crate::catalog::guide::GUIDE;
use crate::cli::architecture::{
    ArchitectureBackend, CliOutput, ImpactOptions, ImportEdge as ArchImportEdge, ImportGraph as ArchImportGraph,
    InitOptions, MapOptions, run_impact, run_init, run_map,
};
use crate::cli::rendering::{render_json, render_text};
use crate::contract::{cwd_exclude_patterns, load_contract};
use crate::engine::{default_jobs, execute_checks};
use crate::files::discovery::{discover_changed_files, discover_changed_lines, discover_files, missing_paths};
use crate::files::path_roles::is_test_path;
use crate::imports::repository::graph::build_import_graph;
use crate::project::inspect_project;
use crate::reports::findings::{Finding, FindingKind, Severity};
use crate::reports::report::{Report, build_report};
use crate::reports::triage::DependencyEdge;
use crate::services::osv_scanner::scan_lockfile;
use crate::syntax::{FunctionSpan, Language, ParsedFile};

pub const EXIT_CLEAN: i32 = 0;
pub const EXIT_ERRORS_FOUND: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_INCOMPLETE_VERIFICATION: i32 = 3;

const WHOLE_FILE_DIFF_CHECKS: &[&str] = &[
    "STR-1", "STR-7", "STR-9", "STR-12", "STR-15", "STR-19", "SAFE-12", "TEST-9", "DEP-3", "DEP-6", "DEP-7", "DEP-8",
    "DEP-9", "DEP-10", "DEP-12", "DEP-13", "DEP-14", "DEP-15",
];

const FUNCTION_ANCHORED_CHECKS: &[&str] = &["STR-2", "STR-3", "TEST-7"];

#[derive(Parser, Debug)]
#[command(
    name = "pristine",
    version = env!("CARGO_PKG_VERSION"),
    about = "Check predictable code structure and supported defect patterns."
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Check files and directories
    Check(CheckArgs),
    /// Check the repository tooling contract (PROJ-1 to PROJ-4)
    Project(ProjectArgs),
    /// Audit resolved dependencies with optional OSV-Scanner
    Audit(AuditArgs),
    /// Compute reverse blast radius and affected tests for changed files
    Impact(ImpactArgs),
    /// Print a deterministic architectural atlas of the repository
    Map(MapArgs),
    /// Infer a starter pristine.toml contract from the repository
    Init(InitArgs),
    /// Print the short implementation guide
    Guide,
    /// List executable checks
    Checks(ChecksArgs),
}

#[derive(Args, Debug)]
struct CheckArgs {
    /// Files or directories to check
    paths: Vec<PathBuf>,
    /// Check files modified in git working tree/index plus untracked files
    #[arg(long, conflicts_with = "diff")]
    changed: bool,
    /// Check files changed relative to git REF plus untracked files
    #[arg(long, value_name = "REF", conflicts_with = "changed")]
    diff: Option<String>,
    /// Report only findings on added or modified lines (requires --changed or --diff)
    #[arg(long)]
    diff_lines: bool,
    /// Skip paths matching this glob relative to cwd
    #[arg(long, value_name = "GLOB", action = ArgAction::Append)]
    exclude: Vec<String>,
    /// Run at most N worker threads, at least 1
    #[arg(long, value_name = "N", value_parser = parse_positive_usize)]
    jobs: Option<usize>,
    /// Check every file again instead of reusing cached results
    #[arg(long)]
    no_cache: bool,
    /// Include the offending source line with each finding
    #[arg(long)]
    context: bool,
    /// Triage ordering: 'density' or 'topo'
    #[arg(long, default_value = "density", value_parser = ["density", "topo"])]
    triage: String,
    /// Report only findings matching this check ID or group prefix
    #[arg(long, value_name = "ID", action = ArgAction::Append)]
    only: Vec<String>,
    /// Exit with code 1 when warnings are reported
    #[arg(long)]
    fail_on_warning: bool,
    /// Print a JSON report instead of text lines
    #[arg(long)]
    json: bool,
    /// Print at most N findings
    #[arg(long, value_name = "N", value_parser = parse_positive_usize)]
    max: Option<usize>,
}

#[derive(Args, Debug)]
struct ProjectArgs {
    /// Repository root, default '.'
    #[arg(default_value = ".")]
    path: PathBuf,
    #[arg(long, value_name = "ID", action = ArgAction::Append)]
    only: Vec<String>,
    #[arg(long)]
    fail_on_warning: bool,
    #[arg(long)]
    json: bool,
    #[arg(long, value_name = "N", value_parser = parse_positive_usize)]
    max: Option<usize>,
}

#[derive(Args, Debug)]
struct AuditArgs {
    /// uv.lock or directory containing a root uv.lock
    path: PathBuf,
    #[arg(long)]
    json: bool,
    #[arg(long, value_name = "N", value_parser = parse_positive_usize)]
    max: Option<usize>,
}

#[derive(Args, Debug)]
struct ImpactArgs {
    paths: Vec<PathBuf>,
    #[arg(long, conflicts_with = "diff")]
    changed: bool,
    #[arg(long, value_name = "REF", conflicts_with = "changed")]
    diff: Option<String>,
    #[arg(long)]
    tests_only: bool,
    #[arg(long, value_name = "PCT")]
    max_blast_radius: Option<i64>,
    #[arg(long)]
    json: bool,
}

#[derive(Args, Debug)]
struct MapArgs {
    #[arg(default_value = ".")]
    path: PathBuf,
    #[arg(long)]
    json: bool,
}

#[derive(Args, Debug)]
struct InitArgs {
    #[arg(default_value = ".")]
    path: PathBuf,
    #[arg(long)]
    write: bool,
    #[arg(long)]
    force: bool,
}

#[derive(Args, Debug)]
struct ChecksArgs {
    filters: Vec<String>,
    #[arg(long)]
    json: bool,
}

fn parse_positive_usize(s: &str) -> Result<usize, String> {
    let val: usize = s.parse().map_err(|_| format!("invalid integer: {s}"))?;
    if val < 1 {
        return Err(format!("must be at least 1, got {val}"));
    }
    Ok(val)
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

fn validate_selectors(selectors: &[String]) -> bool {
    if selectors.is_empty() {
        return true;
    }
    let (_, unknown) = select_entries(selectors);
    if !unknown.is_empty() {
        eprintln!("pristine: unknown check selector: {}", unknown.join(", "));
        return false;
    }
    true
}

fn filter_by_selectors(mut report: Report, selectors: &[String]) -> Report {
    if selectors.is_empty() {
        return report;
    }
    report.findings.retain(|f| {
        f.kind == FindingKind::Verification || selectors.iter().any(|sel| matches_selector(&f.check_id, sel))
    });
    report
}

fn function_spans(path: &str) -> Vec<FunctionSpan> {
    let file = Path::new(path);
    let Some(language) = Language::from_path(file) else {
        return Vec::new();
    };
    let Ok(bytes) = std::fs::read(file) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes).into_owned();
    ParsedFile::parse(path.to_string(), language, text, is_test_path(file))
        .map(|p| p.functions())
        .unwrap_or_default()
}

fn touches_function(finding: &Finding, allowed: &BTreeSet<u32>, spans: &[FunctionSpan]) -> bool {
    let is_nesting = finding.check_id == "STR-3";
    spans.iter().any(|span| {
        let matches_span = if is_nesting {
            span.start_line <= finding.line && finding.line <= span.end_line
        } else {
            span.start_line == finding.line
        };
        matches_span
            && allowed
                .iter()
                .any(|&line| span.start_line <= line as usize && (line as usize) <= span.end_line)
    })
}

fn filter_by_diff_lines(mut report: Report, line_ranges: &BTreeMap<String, Option<BTreeSet<u32>>>) -> Report {
    let mut span_cache: FxHashMap<String, Vec<FunctionSpan>> = FxHashMap::default();
    report.findings.retain(|finding| {
        if finding.kind == FindingKind::Verification {
            return true;
        }
        let Some(allowed_opt) = line_ranges.get(&finding.path) else {
            return false;
        };
        let Some(allowed) = allowed_opt else {
            return true;
        };
        if u32::try_from(finding.line).is_ok_and(|ln| allowed.contains(&ln))
            || WHOLE_FILE_DIFF_CHECKS.contains(&finding.check_id.as_str())
        {
            return true;
        }
        if FUNCTION_ANCHORED_CHECKS.contains(&finding.check_id.as_str()) {
            let spans = span_cache
                .entry(finding.path.clone())
                .or_insert_with(|| function_spans(&finding.path));
            return touches_function(finding, allowed, spans);
        }
        false
    });
    report
}

fn print_report(
    report: Report,
    only: &[String],
    json: bool,
    max: Option<usize>,
    context: bool,
    triage: &str,
    fail_on_warning: bool,
    edges: Option<&[DependencyEdge]>,
) -> i32 {
    let filtered = filter_by_selectors(report, only);
    let rendered = if json {
        render_json(&filtered, max, context, triage, edges)
    } else {
        render_text(&filtered, max, context, triage, edges)
    };
    println!("{rendered}");
    let has_err = filtered.count(Severity::Error) > 0 || (fail_on_warning && filtered.count(Severity::Warning) > 0);
    exit_code(filtered.verification_failed(), has_err)
}

fn scope_error(diff: Option<&str>) -> Report {
    let scope = match diff {
        Some(d) => format!("--diff {d}"),
        None => "--changed".to_string(),
    };
    let mut unchecked = BTreeMap::new();
    unchecked.insert(".".to_string(), format!("could not resolve git changes for {scope}"));
    Report {
        findings: Vec::new(),
        unchecked,
        skipped: BTreeMap::new(),
        checked_files: 0,
        missing: Vec::new(),
        unsupported: BTreeMap::new(),
    }
}

fn run_check(args: CheckArgs) -> i32 {
    if args.diff_lines && !args.changed && args.diff.is_none() {
        eprintln!("pristine: --diff-lines requires --changed or --diff REF");
        return EXIT_USAGE;
    }
    if args.paths.is_empty() && !args.changed && args.diff.is_none() {
        eprintln!("pristine: provide at least one path, or pass --changed or --diff REF");
        return EXIT_USAGE;
    }
    if !validate_selectors(&args.only) {
        return EXIT_USAGE;
    }

    let anchor = args
        .paths
        .iter()
        .find(|p| p.exists())
        .cloned()
        .unwrap_or_else(|| PathBuf::from("."));

    let extra_excludes = match load_contract(Some(&anchor)) {
        Ok(contract) => cwd_exclude_patterns(&contract.exclude, contract.root_dir.as_deref()),
        Err(error) => {
            let mut unchecked = BTreeMap::new();
            unchecked.insert(error.path, error.message);
            let report = Report {
                findings: Vec::new(),
                unchecked,
                skipped: BTreeMap::new(),
                checked_files: 0,
                missing: Vec::new(),
                unsupported: BTreeMap::new(),
            };
            return print_report(
                report,
                &args.only,
                args.json,
                args.max,
                args.context,
                &args.triage,
                args.fail_on_warning,
                None,
            );
        }
    };

    let mut all_excludes = extra_excludes;
    all_excludes.extend(args.exclude.iter().cloned());

    let _ls_cache = crate::files::git::cache_ls_files();

    let files_opt = if args.changed || args.diff.is_some() {
        discover_changed_files(&args.paths, &all_excludes, args.diff.as_deref())
    } else {
        Some(discover_files(&args.paths, &all_excludes))
    };

    let line_ranges = if args.diff_lines {
        discover_changed_lines(&args.paths, args.diff.as_deref())
    } else {
        None
    };

    let Some(files) = files_opt else {
        return print_report(
            scope_error(args.diff.as_deref()),
            &args.only,
            args.json,
            args.max,
            args.context,
            &args.triage,
            args.fail_on_warning,
            None,
        );
    };

    if args.diff_lines && line_ranges.is_none() {
        return print_report(
            scope_error(args.diff.as_deref()),
            &args.only,
            args.json,
            args.max,
            args.context,
            &args.triage,
            args.fail_on_warning,
            None,
        );
    }

    let graph_files = if (args.changed || args.diff.is_some()) && !files.is_empty() {
        let targets = if args.paths.is_empty() {
            vec![PathBuf::from(".")]
        } else {
            args.paths.clone()
        };
        Some(discover_files(&targets, &all_excludes))
    } else {
        None
    };

    let jobs = args.jobs.unwrap_or_else(default_jobs);
    let need_edges = args.triage == "topo";
    let exec = execute_checks(
        &files,
        jobs,
        args.no_cache,
        &args.only,
        need_edges,
        graph_files.as_deref(),
    );

    let missing = missing_paths(&args.paths);
    let mut report = build_report(&exec.outcomes, exec.path_findings, missing);
    if let Some(ranges) = line_ranges {
        report = filter_by_diff_lines(report, &ranges);
    }

    print_report(
        report,
        &args.only,
        args.json,
        args.max,
        args.context,
        &args.triage,
        args.fail_on_warning,
        exec.edges.as_deref(),
    )
}

fn run_project(args: ProjectArgs) -> i32 {
    if !validate_selectors(&args.only) {
        return EXIT_USAGE;
    }
    if !args.path.is_dir() {
        eprintln!("pristine: not a directory: {}", args.path.display());
        return EXIT_USAGE;
    }
    let report = inspect_project(&args.path);
    print_report(
        report,
        &args.only,
        args.json,
        args.max,
        false,
        "density",
        args.fail_on_warning,
        None,
    )
}

fn run_audit(args: AuditArgs) -> i32 {
    let result = scan_lockfile(&args.path);
    let report = evaluate_scanner(&result);
    let rendered = if args.json {
        render_audit_json(&report, args.max)
    } else {
        render_audit_text(&report, args.max)
    };
    println!("{rendered}");
    audit_exit_code(&report)
}

struct LiveArchitectureBackend;

impl ArchitectureBackend for LiveArchitectureBackend {
    fn discover_files(&self, paths: &[PathBuf], excludes: &[String]) -> Vec<String> {
        discover_files(paths, excludes)
    }

    fn import_graph(&self, paths: &[String]) -> ArchImportGraph {
        let graph = build_import_graph(paths);
        ArchImportGraph {
            sources: graph.sources.into_keys().collect(),
            edges: graph
                .edges
                .into_iter()
                .map(|e| ArchImportEdge::new(e.source, e.target, e.line))
                .collect(),
        }
    }

    fn discover_changed_files(
        &self,
        paths: &[PathBuf],
        excludes: &[String],
        diff: Option<&str>,
    ) -> Option<Vec<String>> {
        discover_changed_files(paths, excludes, diff)
    }
}

fn emit_cli_output(out: CliOutput) -> i32 {
    if !out.stdout.is_empty() {
        print!("{}", out.stdout);
    }
    if !out.stderr.is_empty() {
        eprint!("{}", out.stderr);
    }
    out.exit_code
}

pub fn run(args: &[String]) -> i32 {
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(err) => {
            let code = err.exit_code();
            let _ = err.print();
            return code;
        }
    };

    match cli.command {
        Commands::Check(a) => run_check(a),
        Commands::Project(a) => run_project(a),
        Commands::Audit(a) => run_audit(a),
        Commands::Impact(a) => emit_cli_output(run_impact(
            &ImpactOptions {
                paths: a.paths,
                changed: a.changed,
                diff: a.diff,
                tests_only: a.tests_only,
                max_blast_radius: a.max_blast_radius,
                json: a.json,
                exclude: Vec::new(),
            },
            &LiveArchitectureBackend,
        )),
        Commands::Map(a) => emit_cli_output(run_map(
            &MapOptions {
                path: a.path,
                json: a.json,
            },
            &LiveArchitectureBackend,
        )),
        Commands::Init(a) => emit_cli_output(run_init(
            &InitOptions {
                path: a.path,
                write: a.write,
                force: a.force,
            },
            &LiveArchitectureBackend,
        )),
        Commands::Guide => {
            print!("{GUIDE}");
            EXIT_CLEAN
        }
        Commands::Checks(a) => {
            let (entries, unknown) = select_entries(&a.filters);
            if !unknown.is_empty() {
                eprintln!("pristine: unknown check selector: {}", unknown.join(", "));
                return EXIT_USAGE;
            }
            if a.json {
                println!("{}", render_checks_json(&entries));
            } else {
                println!("{}", render_checks_text(&entries));
            }
            EXIT_CLEAN
        }
    }
}
