use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::cli::architecture::graph::{contract_exclude_patterns, load_safe_contract};
use crate::cli::architecture::impact::model::{ImpactOptions, ImpactReport, compute_impact, exceeds_blast_radius};
use crate::cli::architecture::types::{
    ArchitectureBackend, CliOutput, EXIT_CLEAN, EXIT_THRESHOLD_EXCEEDED, EXIT_UNRESOLVED, EXIT_USAGE, ImportGraph,
    json_pretty,
};

#[derive(Serialize)]
struct ImpactDocument<'a> {
    touched: &'a [String],
    direct_dependents: &'a [String],
    transitive_dependents: &'a [String],
    transitive_dependent_count: usize,
    total_production_files: usize,
    blast_radius_pct: f64,
    affected_features: &'a [String],
    affected_tests: &'a [String],
    global_impact: bool,
}

#[derive(Serialize)]
struct ErrorDocument<'a> {
    error: &'a str,
}

pub fn run_impact_with_graph(options: &ImpactOptions, touched: Vec<String>, graph: ImportGraph) -> CliOutput {
    let report = compute_impact(&touched, &graph.sources, &graph.edges);
    let exit_code = if exceeds_blast_radius(&report, options.max_blast_radius) {
        EXIT_THRESHOLD_EXCEEDED
    } else {
        EXIT_CLEAN
    };
    CliOutput::stdout(exit_code, render_output(&report, options))
}

pub fn run_impact(options: &ImpactOptions, backend: &dyn ArchitectureBackend) -> CliOutput {
    if options.paths.is_empty() && !options.changed && options.diff.is_none() {
        return CliOutput::stderr(
            EXIT_USAGE,
            "pristine: provide at least one path, or pass --changed or --diff REF\n".to_string(),
        );
    }
    let anchor = options
        .paths
        .iter()
        .find(|path| path.exists())
        .map_or(Path::new("."), PathBuf::as_path);
    let contract = match load_safe_contract(anchor) {
        Ok(contract) => contract,
        Err(error) => return emit_error(&error.message, EXIT_USAGE, options.json),
    };
    let mut excludes = contract_exclude_patterns(Some(&contract));
    excludes.extend(options.exclude.iter().cloned());
    let touched = touched_files(options, backend, &excludes);
    let Some(touched) = touched else {
        return git_error(options);
    };
    let graph = backend.import_graph(&graph_paths(options, backend, &excludes, &touched));
    run_impact_with_graph(options, touched, graph)
}

pub fn render_impact_text(report: &ImpactReport, max_blast_radius: Option<i64>) -> String {
    let mut lines = vec!["Impact analysis".to_string()];
    lines.extend(format_list("touched", &report.touched));
    lines.extend(format_list("direct dependents", &report.direct_dependents));
    lines.push(format!(
        "transitive dependents: {} / {} production files ({:.1}%)",
        report.transitive_dependents.len(),
        report.total_production_files,
        report.blast_radius_pct
    ));
    lines.extend(report.transitive_dependents.iter().map(|item| format!("  - {item}")));
    lines.push(format!("affected features: {}", features(report)));
    lines.extend(format_list("affected tests", &report.affected_tests));
    lines.push(format!("global impact: {}", yes_no(report.global_impact)));
    if let Some(maximum) = max_blast_radius.filter(|maximum| exceeds_blast_radius(report, Some(*maximum))) {
        lines.push(format!(
            "blast radius {:.1}% exceeds max {maximum}%",
            report.blast_radius_pct
        ));
    }
    let mut output = lines.join("\n");
    output.push('\n');
    output
}

pub fn render_impact_json(report: &ImpactReport) -> String {
    json_pretty(&ImpactDocument {
        touched: &report.touched,
        direct_dependents: &report.direct_dependents,
        transitive_dependents: &report.transitive_dependents,
        transitive_dependent_count: report.transitive_dependents.len(),
        total_production_files: report.total_production_files,
        blast_radius_pct: report.blast_radius_pct,
        affected_features: &report.affected_features,
        affected_tests: &report.affected_tests,
        global_impact: report.global_impact,
    })
}

fn git_error(options: &ImpactOptions) -> CliOutput {
    let scope = options
        .diff
        .as_deref()
        .map_or_else(|| "--changed".to_string(), |diff| format!("--diff {diff}"));
    let message = format!("could not resolve git changes for {scope}");
    emit_error(&message, EXIT_UNRESOLVED, options.json)
}

fn touched_files(
    options: &ImpactOptions,
    backend: &dyn ArchitectureBackend,
    excludes: &[String],
) -> Option<Vec<String>> {
    if options.changed || options.diff.is_some() {
        backend.discover_changed_files(&options.paths, excludes, options.diff.as_deref())
    } else {
        Some(backend.discover_files(&options.paths, excludes))
    }
}

fn graph_paths(
    options: &ImpactOptions,
    backend: &dyn ArchitectureBackend,
    excludes: &[String],
    touched: &[String],
) -> Vec<String> {
    let root = backend.workspace_root(&options.paths);
    let workspace_files = backend.discover_files(&[root], excludes);
    touched
        .iter()
        .chain(workspace_files.iter())
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn render_output(report: &ImpactReport, options: &ImpactOptions) -> String {
    if options.tests_only {
        return render_tests_only(report, options.json);
    }
    if options.json {
        render_impact_json(report)
    } else {
        render_impact_text(report, options.max_blast_radius)
    }
}

fn render_tests_only(report: &ImpactReport, as_json: bool) -> String {
    if as_json {
        return json_pretty(&report.affected_tests);
    }
    let mut output = report.affected_tests.join("\n");
    if !report.affected_tests.is_empty() {
        output.push('\n');
    }
    output
}

fn emit_error(message: &str, exit_code: i32, as_json: bool) -> CliOutput {
    if as_json {
        CliOutput::stdout(exit_code, json_pretty(&ErrorDocument { error: message }))
    } else {
        CliOutput::stderr(exit_code, format!("pristine: {message}\n"))
    }
}

fn format_list(title: &str, items: &[String]) -> Vec<String> {
    if items.is_empty() {
        return vec![format!("{title}: 0")];
    }
    let mut lines = vec![format!("{title}: {}", items.len())];
    lines.extend(items.iter().map(|item| format!("  - {item}")));
    lines
}

fn features(report: &ImpactReport) -> String {
    if report.affected_features.is_empty() {
        "none".to_string()
    } else {
        report.affected_features.join(", ")
    }
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}
