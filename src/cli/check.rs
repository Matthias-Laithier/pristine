use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::cli::args::CheckArgs;
use crate::cli::output::{
    EXIT_USAGE, LineRanges, RenderOptions, filter_by_diff_lines, print_report, validate_selectors,
};
use crate::contract::{Contract, cwd_exclude_patterns, load_contract};
use crate::engine::{Workers, default_jobs, execute_checks, needs_repository_graph};
use crate::files::discovery::{discover_changed_files, discover_changed_lines, discover_files, missing_paths};
use crate::reports::report::{Report, build_report_owned};
use crate::services::outcome_cache::target_root_for_paths;

pub fn run_check(args: CheckArgs) -> i32 {
    if let Some(code) = usage_code(&args) {
        return code;
    }
    let options = render_options(&args);
    let contract = match load_contract(Some(&anchor_path(&args.paths))) {
        Ok(contract) => contract,
        Err(error) => return print_report(unchecked_report(error.path, error.message), options),
    };
    run_discovered(&args, &excludes_for(&args, &contract), options)
}

fn usage_code(args: &CheckArgs) -> Option<i32> {
    if args.diff_lines && !args.changed && args.diff.is_none() {
        eprintln!("pristine: --diff-lines requires --changed or --diff REF");
        return Some(EXIT_USAGE);
    }
    if args.paths.is_empty() && !args.changed && args.diff.is_none() {
        eprintln!("pristine: provide at least one path, or pass --changed or --diff REF");
        return Some(EXIT_USAGE);
    }
    (!validate_selectors(&args.only)).then_some(EXIT_USAGE)
}

fn render_options(args: &CheckArgs) -> RenderOptions<'_> {
    RenderOptions {
        only: &args.only,
        json: args.json,
        max: args.max,
        context: args.context,
        triage: &args.triage,
        fail_on_warning: args.fail_on_warning,
        edges: None,
    }
}

fn anchor_path(paths: &[PathBuf]) -> PathBuf {
    paths
        .iter()
        .find(|path| path.exists())
        .cloned()
        .unwrap_or_else(|| PathBuf::from("."))
}

fn excludes_for(args: &CheckArgs, contract: &Contract) -> Vec<String> {
    let mut excludes = cwd_exclude_patterns(&contract.exclude, contract.root_dir.as_deref());
    excludes.extend(args.exclude.iter().cloned());
    excludes
}

fn unchecked_report(path: String, message: String) -> Report {
    Report {
        unchecked: BTreeMap::from([(path, message)]),
        ..Report::empty()
    }
}

fn scope_error(diff: Option<&str>) -> Report {
    let scope = diff.map_or_else(|| "--changed".to_string(), |reference| format!("--diff {reference}"));
    unchecked_report(".".to_string(), format!("could not resolve git changes for {scope}"))
}

fn discover_scope(args: &CheckArgs, excludes: &[String]) -> Option<Vec<String>> {
    if args.changed || args.diff.is_some() {
        discover_changed_files(&args.paths, excludes, args.diff.as_deref())
    } else {
        Some(discover_files(&args.paths, excludes))
    }
}

fn graph_files(args: &CheckArgs, excludes: &[String], files: &[String]) -> Option<Vec<String>> {
    if !(args.changed || args.diff.is_some()) || files.is_empty() {
        return None;
    }
    if args.triage != "topo" && !needs_repository_graph(&args.only) {
        return None;
    }
    let targets = if args.paths.is_empty() {
        vec![PathBuf::from(".")]
    } else {
        args.paths.clone()
    };
    Some(discover_files(&targets, excludes))
}

fn run_discovered(args: &CheckArgs, excludes: &[String], options: RenderOptions<'_>) -> i32 {
    let _ls_cache = crate::files::git::cache_ls_files();
    let _stats = crate::files::paths::fresh_file_stats();
    let Some(files) = discover_scope(args, excludes) else {
        return print_report(scope_error(args.diff.as_deref()), options);
    };
    let line_ranges = if args.diff_lines {
        discover_changed_lines(&args.paths, args.diff.as_deref())
    } else {
        None
    };
    if args.diff_lines && line_ranges.is_none() {
        return print_report(scope_error(args.diff.as_deref()), options);
    }
    print_checked(args, excludes, &files, line_ranges, options)
}

fn is_full_repo_root_scan(paths: &[PathBuf], cache_root: &Path) -> bool {
    let target = match paths {
        [] => Path::new("."),
        [single] => single.as_path(),
        _ => return false,
    };
    let (Ok(dir), Ok(root)) = (target.canonicalize(), cache_root.canonicalize()) else {
        return false;
    };
    dir == root && dir.is_dir() && dir.join(".git").exists()
}

fn file_workers(args: &CheckArgs) -> Workers {
    Workers {
        jobs: args.jobs.unwrap_or_else(default_jobs),
        in_process: args.in_process,
    }
}

fn print_checked(
    args: &CheckArgs,
    excludes: &[String],
    files: &[String],
    line_ranges: Option<LineRanges>,
    options: RenderOptions<'_>,
) -> i32 {
    let graph_files = graph_files(args, excludes, files);
    let cache_root = (!args.no_cache).then(|| target_root_for_paths(&args.paths)).flatten();
    let allow = cache_root
        .as_deref()
        .is_some_and(|root| excludes.is_empty() && is_full_repo_root_scan(&args.paths, root));
    let exec = execute_checks(
        files,
        file_workers(args),
        cache_root.as_deref(),
        allow,
        &args.only,
        args.triage == "topo",
        graph_files.as_deref(),
    );
    let report = build_report_owned(exec.outcomes, exec.path_findings, missing_paths(&args.paths));
    let report = match line_ranges {
        Some(ranges) => filter_by_diff_lines(report, &ranges),
        None => report,
    };
    let edges = exec.edges.as_deref();
    print_report(report, RenderOptions { edges, ..options })
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
