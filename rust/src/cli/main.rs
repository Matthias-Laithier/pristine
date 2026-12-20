use std::path::PathBuf;

use clap::Parser;

use crate::audit::render::{
    audit_exit_code, evaluate_scanner, render_json as render_audit_json, render_text as render_audit_text,
};
use crate::catalog::check_listing::{render_checks_text, select_entries};
use crate::catalog::guide::GUIDE;
use crate::cli::architecture::{
    ArchitectureBackend, ImpactOptions, ImportEdge, ImportGraph, InitOptions, MapOptions,
    run_impact as run_impact_report, run_init as run_init_report, run_map as run_map_report,
};
use crate::cli::args::{AuditArgs, ChecksArgs, Cli, Commands, ImpactArgs, InitArgs, MapArgs, ProjectArgs};
use crate::cli::check::run_check;
use crate::cli::output::{RenderOptions, emit_cli_output, print_rendered, print_report, validate_selectors};
use crate::files::discovery::{discover_changed_files, discover_files};
use crate::imports::repository::graph::build_import_graph;
use crate::project::inspect_project;
use crate::services::osv_scanner::scan_lockfile;

pub use crate::cli::output::{EXIT_CLEAN, EXIT_ERRORS_FOUND, EXIT_INCOMPLETE_VERIFICATION, EXIT_USAGE, exit_code};

pub fn run(args: &[String]) -> i32 {
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(error) => {
            let code = error.exit_code();
            let _ = error.print();
            return code;
        }
    };
    match cli.command {
        Commands::Check(args) => run_check(args),
        Commands::Project(args) => run_project(args),
        Commands::Audit(args) => run_audit(args),
        Commands::Impact(args) => run_impact(args),
        Commands::Map(args) => run_map(args),
        Commands::Init(args) => run_init(args),
        Commands::Guide => run_guide(),
        Commands::Checks(args) => run_checks(args),
    }
}

pub fn run_project(args: ProjectArgs) -> i32 {
    if !validate_selectors(&args.only) {
        return EXIT_USAGE;
    }
    if !args.path.is_dir() {
        eprintln!("pristine: not a directory: {}", args.path.display());
        return EXIT_USAGE;
    }
    let options = RenderOptions {
        only: &args.only,
        json: args.json,
        max: args.max,
        context: false,
        triage: "density",
        fail_on_warning: args.fail_on_warning,
        edges: None,
    };
    print_report(inspect_project(&args.path), options)
}

pub fn run_audit(args: AuditArgs) -> i32 {
    let report = evaluate_scanner(&scan_lockfile(&args.path));
    let rendered = if args.json {
        match render_audit_json(&report, args.max) {
            Ok(json) => json,
            Err(error) => {
                eprintln!("pristine: cannot serialize audit report: {error}");
                return EXIT_INCOMPLETE_VERIFICATION;
            }
        }
    } else {
        render_audit_text(&report, args.max)
    };
    print_rendered(&rendered);
    audit_exit_code(&report)
}

pub fn run_guide() -> i32 {
    print!("{GUIDE}");
    EXIT_CLEAN
}

pub fn run_checks(args: ChecksArgs) -> i32 {
    let (mut entries, unknown) = select_entries(&args.filters);
    if !unknown.is_empty() {
        eprintln!("pristine: unknown check selector: {}", unknown.join(", "));
        return EXIT_USAGE;
    }
    if let Some(language) = args.language {
        let name = language.to_ascii_lowercase();
        entries.retain(|entry| entry.languages.contains(&name.as_str()));
    }
    if args.json {
        match serde_json::to_string_pretty(&entries) {
            Ok(json) => println!("{json}"),
            Err(error) => {
                eprintln!("pristine: cannot serialize checks: {error}");
                return EXIT_INCOMPLETE_VERIFICATION;
            }
        }
    } else if !entries.is_empty() {
        println!("{}", render_checks_text(&entries));
    }
    EXIT_CLEAN
}

pub struct LiveArchitectureBackend;

impl ArchitectureBackend for LiveArchitectureBackend {
    fn discover_files(&self, paths: &[PathBuf], excludes: &[String]) -> Vec<String> {
        discover_files(paths, excludes)
    }

    fn import_graph(&self, paths: &[String]) -> ImportGraph {
        let graph = build_import_graph(paths);
        ImportGraph {
            sources: graph.sources.into_keys().collect(),
            edges: graph
                .edges
                .into_iter()
                .map(|edge| ImportEdge::new(edge.source, edge.target, edge.line))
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

pub fn run_impact(args: ImpactArgs) -> i32 {
    let options = ImpactOptions {
        paths: args.paths,
        changed: args.changed,
        diff: args.diff,
        tests_only: args.tests_only,
        max_blast_radius: args.max_blast_radius,
        json: args.json,
        exclude: Vec::new(),
    };
    emit_cli_output(run_impact_report(&options, &LiveArchitectureBackend))
}

pub fn run_map(args: MapArgs) -> i32 {
    let options = MapOptions {
        path: args.path,
        json: args.json,
    };
    emit_cli_output(run_map_report(&options, &LiveArchitectureBackend))
}

pub fn run_init(args: InitArgs) -> i32 {
    let options = InitOptions {
        path: args.path,
        write: args.write,
        force: args.force,
    };
    emit_cli_output(run_init_report(&options, &LiveArchitectureBackend))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_distinguishes_unknown_selectors_from_empty_catalog_intersections() {
        let invoke = |args: &[&str]| run(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>());
        assert_eq!(
            invoke(&["pristine", "checks", "PROJ", "--language", "rust"]),
            EXIT_CLEAN
        );
        assert_eq!(invoke(&["pristine", "checks", "unknown"]), EXIT_USAGE);
        assert_eq!(invoke(&["pristine", "check", "--diff-lines", "src"]), EXIT_USAGE);
        assert_eq!(invoke(&["pristine", "check", "--only", "unknown", "src"]), EXIT_USAGE);
    }
}
