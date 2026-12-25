use std::path::PathBuf;

use clap::{ArgAction, Args, Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(
    name = "pristine",
    version = env!("CARGO_PKG_VERSION"),
    about = "Check predictable code structure and supported defect patterns."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    #[command(about = "Check files and directories")]
    Check(CheckArgs),
    #[command(about = "Check the repository tooling contract (PROJ checks)")]
    Project(ProjectArgs),
    #[command(about = "Audit resolved dependencies with optional OSV-Scanner")]
    Audit(AuditArgs),
    #[command(about = "Compute reverse blast radius and affected tests for changed files")]
    Impact(ImpactArgs),
    #[command(about = "Print a deterministic architectural atlas of the repository")]
    Map(MapArgs),
    #[command(about = "Infer a starter pristine.toml contract from the repository")]
    Init(InitArgs),
    #[command(about = "Print the short implementation guide")]
    Guide,
    #[command(about = "List executable checks")]
    Checks(ChecksArgs),
}

#[derive(Args, Debug)]
pub struct CheckArgs {
    #[arg(help = "Files or directories to check")]
    pub paths: Vec<PathBuf>,
    #[arg(
        long,
        conflicts_with = "diff",
        help = "Check files modified in git working tree/index plus untracked files"
    )]
    pub changed: bool,
    #[arg(
        long,
        value_name = "REF",
        conflicts_with = "changed",
        help = "Check files changed relative to git REF plus untracked files"
    )]
    pub diff: Option<String>,
    #[arg(
        long,
        help = "Report only findings on added or modified lines (requires --changed or --diff)"
    )]
    pub diff_lines: bool,
    #[arg(
        long,
        value_name = "GLOB",
        action = ArgAction::Append,
        help = "Skip paths matching this glob relative to cwd"
    )]
    pub exclude: Vec<String>,
    #[arg(
        long,
        value_name = "N",
        value_parser = parse_positive_usize,
        help = "Run at most N file workers (default: available CPU cores, at least 1)"
    )]
    pub jobs: Option<usize>,
    #[arg(
        long,
        help = "Use threads for trusted files; no per-file timeout or native crash isolation"
    )]
    pub in_process: bool,
    #[arg(long, help = "Check every file again instead of reusing cached results")]
    pub no_cache: bool,
    #[arg(long, help = "Include the offending source line with each finding")]
    pub context: bool,
    #[arg(
        long,
        default_value = "density",
        value_parser = ["density", "topo"],
        help = "Triage ordering: 'density' or 'topo'"
    )]
    pub triage: String,
    #[arg(
        long,
        value_name = "ID",
        action = ArgAction::Append,
        help = "Report only findings matching this check ID or group prefix"
    )]
    pub only: Vec<String>,
    #[arg(long, help = "Exit with code 1 when warnings are reported")]
    pub fail_on_warning: bool,
    #[arg(long, help = "Print a JSON report instead of text lines")]
    pub json: bool,
    #[arg(
        long,
        value_name = "N",
        value_parser = parse_positive_usize,
        help = "Print at most N findings"
    )]
    pub max: Option<usize>,
}

#[derive(Args, Debug)]
pub struct ProjectArgs {
    #[arg(default_value = ".", help = "Repository root, default '.'")]
    pub path: PathBuf,
    #[arg(long, value_name = "ID", action = ArgAction::Append)]
    pub only: Vec<String>,
    #[arg(long)]
    pub fail_on_warning: bool,
    #[arg(long)]
    pub json: bool,
    #[arg(long, value_name = "N", value_parser = parse_positive_usize)]
    pub max: Option<usize>,
}

#[derive(Args, Debug)]
pub struct AuditArgs {
    #[arg(help = "uv.lock or directory containing a root uv.lock")]
    pub path: PathBuf,
    #[arg(long)]
    pub json: bool,
    #[arg(long, value_name = "N", value_parser = parse_positive_usize)]
    pub max: Option<usize>,
}

#[derive(Args, Debug)]
pub struct ImpactArgs {
    pub paths: Vec<PathBuf>,
    #[arg(long, conflicts_with = "diff")]
    pub changed: bool,
    #[arg(long, value_name = "REF", conflicts_with = "changed")]
    pub diff: Option<String>,
    #[arg(long)]
    pub tests_only: bool,
    #[arg(long, value_name = "PCT")]
    pub max_blast_radius: Option<i64>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct MapArgs {
    #[arg(default_value = ".")]
    pub path: PathBuf,
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct InitArgs {
    #[arg(default_value = ".")]
    pub path: PathBuf,
    #[arg(long)]
    pub write: bool,
    #[arg(long)]
    pub force: bool,
}

#[derive(Args, Debug)]
pub struct ChecksArgs {
    pub filters: Vec<String>,
    #[arg(long, value_parser = ["python", "javascript", "typescript", "rust", "sql"], ignore_case = true, help = "Show checks for a language (SQL covers migration paths only)")]
    pub language: Option<String>,
    #[arg(long)]
    pub json: bool,
}

fn parse_positive_usize(s: &str) -> Result<usize, String> {
    let val: usize = s.parse().map_err(|_| format!("invalid integer: {s}"))?;
    if val < 1 {
        return Err(format!("must be at least 1, got {val}"));
    }
    Ok(val)
}

#[cfg(test)]
mod tests;
