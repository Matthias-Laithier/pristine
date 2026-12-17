use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::graph::{
    ArchitectureBackend, ImportEdge, ImportGraph, contract_exclude_patterns, load_safe_contract, reverse_adjacency,
    reverse_closure,
};
use super::paths::{is_test_path, posix_name, posix_parent, posix_parts};
use super::{CliOutput, EXIT_CLEAN, EXIT_THRESHOLD_EXCEEDED, EXIT_UNRESOLVED, EXIT_USAGE, json_pretty};

const GLOBAL_CONFIG_NAMES: &[&str] = &[
    "pyproject.toml",
    "package.json",
    "pristine.toml",
    "conftest.py",
    "Makefile",
];
const MIGRATION_DIRS: &[&str] = &["migrations", "alembic"];
const PERCENT_SCALE: i128 = 100;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImpactReport {
    pub touched: Vec<String>,
    pub direct_dependents: Vec<String>,
    pub transitive_dependents: Vec<String>,
    pub total_production_files: usize,
    pub blast_radius_pct: f64,
    pub affected_features: Vec<String>,
    pub affected_tests: Vec<String>,
    pub global_impact: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ImpactOptions {
    pub paths: Vec<PathBuf>,
    pub changed: bool,
    pub diff: Option<String>,
    pub tests_only: bool,
    pub json: bool,
    pub max_blast_radius: Option<i64>,
    pub exclude: Vec<String>,
}

pub fn is_global_impact_path(path: &str) -> bool {
    let name = posix_name(path);
    if GLOBAL_CONFIG_NAMES.contains(&name) || name.starts_with(".env") {
        return true;
    }
    if name.starts_with("tsconfig") && name.ends_with(".json") {
        return true;
    }
    if is_test_path(path) {
        return false;
    }
    let parts = posix_parts(path);
    let parent_count = parts.len().saturating_sub(1);
    parts[..parent_count]
        .iter()
        .any(|part| MIGRATION_DIRS.contains(&part.to_lowercase().as_str()))
}

fn round_one(value: f64) -> f64 {
    format!("{value:.1}").parse().expect("formatted percentage is numeric")
}

pub fn compute_impact(touched: &[String], sources: &BTreeSet<String>, edges: &[ImportEdge]) -> ImpactReport {
    let touched_set: BTreeSet<String> = touched.iter().cloned().collect();
    let touched_sorted: Vec<String> = touched_set.iter().cloned().collect();
    let reverse = reverse_adjacency(edges);
    let visited = reverse_closure(&touched_sorted, &reverse);
    let closure: BTreeSet<String> = visited.difference(&touched_set).cloned().collect();
    let mut direct_raw = BTreeSet::new();
    for path in &touched_sorted {
        if let Some(importers) = reverse.get(path) {
            direct_raw.extend(importers.iter().cloned());
        }
    }
    direct_raw.retain(|path| !touched_set.contains(path));
    let direct = direct_raw
        .into_iter()
        .filter(|path| !is_test_path(path))
        .collect::<Vec<_>>();
    let transitive = closure
        .iter()
        .filter(|path| !is_test_path(path))
        .cloned()
        .collect::<Vec<_>>();
    let total_prod = sources.iter().filter(|path| !is_test_path(path)).count();
    let blast_pct = if total_prod == 0 {
        0.0
    } else {
        round_one(transitive.len() as f64 * 100.0 / total_prod as f64)
    };
    let features = touched_sorted
        .iter()
        .chain(transitive.iter())
        .map(|path| posix_parent(path))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let tests = visited
        .iter()
        .filter(|path| is_test_path(path))
        .cloned()
        .collect::<Vec<_>>();
    let global_impact = touched_sorted.iter().any(|path| is_global_impact_path(path));
    ImpactReport {
        touched: touched_sorted,
        direct_dependents: direct,
        transitive_dependents: transitive,
        total_production_files: total_prod,
        blast_radius_pct: blast_pct,
        affected_features: features,
        affected_tests: tests,
        global_impact,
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

pub fn exceeds_blast_radius(report: &ImpactReport, max_blast_radius: Option<i64>) -> bool {
    let Some(maximum) = max_blast_radius else {
        return false;
    };
    if report.total_production_files == 0 {
        return false;
    }
    report.transitive_dependents.len() as i128 * PERCENT_SCALE
        > i128::from(maximum) * report.total_production_files as i128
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
    lines.push(format!(
        "affected features: {}",
        if report.affected_features.is_empty() {
            "none".to_string()
        } else {
            report.affected_features.join(", ")
        }
    ));
    lines.extend(format_list("affected tests", &report.affected_tests));
    lines.push(format!(
        "global impact: {}",
        if report.global_impact { "yes" } else { "no" }
    ));
    if exceeds_blast_radius(report, max_blast_radius) {
        lines.push(format!(
            "blast radius {:.1}% exceeds max {}%",
            report.blast_radius_pct,
            max_blast_radius.expect("threshold checked above")
        ));
    }
    let mut output = lines.join("\n");
    output.push('\n');
    output
}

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

#[derive(Serialize)]
struct ErrorDocument<'a> {
    error: &'a str,
}

fn emit_error(message: &str, exit_code: i32, as_json: bool) -> CliOutput {
    if as_json {
        CliOutput::stdout(exit_code, json_pretty(&ErrorDocument { error: message }))
    } else {
        CliOutput::stderr(exit_code, format!("pristine: {message}\n"))
    }
}

fn emit_git_error(diff: Option<&str>, as_json: bool) -> CliOutput {
    let scope = diff.map_or_else(|| "--changed".to_string(), |diff| format!("--diff {diff}"));
    emit_error(
        &format!("could not resolve git changes for {scope}"),
        EXIT_UNRESOLVED,
        as_json,
    )
}

fn render_output(report: &ImpactReport, options: &ImpactOptions) -> String {
    if options.tests_only {
        if options.json {
            return json_pretty(&report.affected_tests);
        }
        let mut output = report.affected_tests.join("\n");
        if !report.affected_tests.is_empty() {
            output.push('\n');
        }
        return output;
    }
    if options.json {
        render_impact_json(report)
    } else {
        render_impact_text(report, options.max_blast_radius)
    }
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
        .map(PathBuf::as_path)
        .unwrap_or(Path::new("."));
    let contract = match load_safe_contract(anchor) {
        Ok(contract) => contract,
        Err(error) => return emit_error(&error.message, EXIT_USAGE, options.json),
    };
    let mut excludes = contract_exclude_patterns(Some(&contract));
    excludes.extend(options.exclude.iter().cloned());
    let touched = if options.changed || options.diff.is_some() {
        backend.discover_changed_files(&options.paths, &excludes, options.diff.as_deref())
    } else {
        Some(backend.discover_files(&options.paths, &excludes))
    };
    let Some(touched) = touched else {
        return emit_git_error(options.diff.as_deref(), options.json);
    };
    let root = backend.workspace_root(&options.paths);
    let workspace_files = backend.discover_files(&[root], &excludes);
    let paths = touched
        .iter()
        .chain(workspace_files.iter())
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let graph = backend.import_graph(&paths);
    run_impact_with_graph(options, touched, graph)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::architecture::test_support::{FakeBackend, TestDir, edge, strings};

    fn sample() -> (Vec<String>, BTreeSet<String>, Vec<ImportEdge>) {
        let touched = strings(&["pkg/core/base.py"]);
        let sources = strings(&[
            "pkg/__init__.py",
            "pkg/core/base.py",
            "pkg/services/worker.py",
            "pkg/api/handler.py",
            "pkg/other/leaf.py",
            "tests/test_handler.py",
        ])
        .into_iter()
        .collect();
        let edges = vec![
            edge("pkg/services/worker.py", "pkg/core/base.py"),
            edge("pkg/api/handler.py", "pkg/services/worker.py"),
            edge("tests/test_handler.py", "pkg/api/handler.py"),
        ];
        (touched, sources, edges)
    }

    fn absolute_sample(temp: &TestDir) -> (Vec<String>, BTreeSet<String>, Vec<ImportEdge>) {
        let (touched, sources, edges) = sample();
        for path in &sources {
            temp.write(path, "VALUE = 1\n");
        }
        let touched = touched.iter().map(|path| temp.absolute(path)).collect();
        let sources = sources.iter().map(|path| temp.absolute(path)).collect();
        let edges = edges
            .iter()
            .map(|edge| ImportEdge::new(temp.absolute(&edge.source), temp.absolute(&edge.target), edge.line))
            .collect();
        (touched, sources, edges)
    }

    #[test]
    fn computes_transitive_blast_radius_features_and_tests() {
        let (touched, sources, edges) = sample();
        let report = compute_impact(&touched, &sources, &edges);
        assert_eq!(report.touched, strings(&["pkg/core/base.py"]));
        assert_eq!(report.direct_dependents, strings(&["pkg/services/worker.py"]));
        assert_eq!(
            report.transitive_dependents,
            strings(&["pkg/api/handler.py", "pkg/services/worker.py"])
        );
        assert_eq!(report.total_production_files, 5);
        assert_eq!(report.blast_radius_pct, 40.0);
        assert_eq!(
            report.affected_features,
            strings(&["pkg/api", "pkg/core", "pkg/services"])
        );
        assert_eq!(report.affected_tests, strings(&["tests/test_handler.py"]));
        assert!(!report.global_impact);
    }

    #[test]
    fn deduplicates_touched_and_excludes_touched_from_dependents() {
        let touched = strings(&["a.py", "a.py", "b.py"]);
        let sources = strings(&["a.py", "b.py", "c.py"]).into_iter().collect();
        let edges = vec![edge("a.py", "b.py"), edge("b.py", "a.py"), edge("c.py", "a.py")];
        let report = compute_impact(&touched, &sources, &edges);
        assert_eq!(report.touched, strings(&["a.py", "b.py"]));
        assert_eq!(report.direct_dependents, strings(&["c.py"]));
        assert_eq!(report.transitive_dependents, strings(&["c.py"]));
    }

    #[test]
    fn percentage_rounding_matches_python_ties_to_even() {
        assert_eq!(round_one(6.25), 6.2);
        assert_eq!(round_one(18.75), 18.8);
        assert_eq!(round_one(0.625), 0.6);
        assert_eq!(round_one(1.875), 1.9);
    }

    #[test]
    fn threshold_uses_exact_counts_not_rounded_percentage() {
        let tiny = ImpactReport {
            touched: strings(&["a.py"]),
            direct_dependents: strings(&["b.py"]),
            transitive_dependents: strings(&["b.py"]),
            total_production_files: 10_000,
            blast_radius_pct: 0.0,
            affected_features: strings(&["."]),
            affected_tests: Vec::new(),
            global_impact: false,
        };
        assert!(exceeds_blast_radius(&tiny, Some(0)));
        let exact = ImpactReport {
            total_production_files: 10,
            blast_radius_pct: 10.0,
            ..tiny
        };
        assert!(!exceeds_blast_radius(&exact, Some(10)));
        assert!(!exceeds_blast_radius(&exact, None));
    }

    #[test]
    fn renders_text_and_json_verbatim() {
        let report = ImpactReport {
            touched: strings(&["a.py"]),
            direct_dependents: Vec::new(),
            transitive_dependents: Vec::new(),
            total_production_files: 1,
            blast_radius_pct: 0.0,
            affected_features: strings(&["."]),
            affected_tests: Vec::new(),
            global_impact: false,
        };
        assert_eq!(
            render_impact_text(&report, None),
            "Impact analysis\ntouched: 1\n  - a.py\ndirect dependents: 0\ntransitive dependents: 0 / 1 production files (0.0%)\naffected features: .\naffected tests: 0\nglobal impact: no\n"
        );
        assert_eq!(
            render_impact_json(&report),
            "{\n  \"touched\": [\n    \"a.py\"\n  ],\n  \"direct_dependents\": [],\n  \"transitive_dependents\": [],\n  \"transitive_dependent_count\": 0,\n  \"total_production_files\": 1,\n  \"blast_radius_pct\": 0.0,\n  \"affected_features\": [\n    \".\"\n  ],\n  \"affected_tests\": [],\n  \"global_impact\": false\n}\n"
        );
    }

    #[test]
    fn identifies_global_config_env_tsconfig_and_migration_paths() {
        for path in [
            "pyproject.toml",
            "package.json",
            "pristine.toml",
            "conftest.py",
            "Makefile",
            ".env.local",
            "tsconfig.base.json",
            "migrations/0001.sql",
            "pkg/Alembic/0001.sql",
        ] {
            assert!(is_global_impact_path(path), "{path}");
        }
        for path in [
            "tests/test_config.py",
            "migrations/test_migration.py",
            "src/app.py",
            "tsconfig.base.JSON",
        ] {
            assert!(!is_global_impact_path(path), "{path}");
        }
    }

    #[test]
    fn impact_entry_validates_arguments_and_git_failures() {
        let backend = FakeBackend::new(Vec::new(), Vec::new());
        let output = run_impact(&ImpactOptions::default(), &backend);
        assert_eq!(output.exit_code, EXIT_USAGE);
        assert_eq!(
            output.stderr,
            "pristine: provide at least one path, or pass --changed or --diff REF\n"
        );

        let temp = TestDir::new();
        let options = ImpactOptions {
            paths: vec![temp.path().to_path_buf()],
            changed: true,
            ..ImpactOptions::default()
        };
        let output = run_impact(&options, &backend);
        assert_eq!(output.exit_code, EXIT_UNRESOLVED);
        assert_eq!(output.stderr, "pristine: could not resolve git changes for --changed\n");
    }

    #[test]
    fn impact_entry_reports_contract_errors_as_json() {
        let temp = TestDir::new();
        temp.write("pristine.toml", "exclude = 123\n");
        temp.write("app.py", "VALUE = 1\n");
        let backend = FakeBackend::new(Vec::new(), Vec::new());
        let options = ImpactOptions {
            paths: vec![temp.path().join("app.py")],
            json: true,
            ..ImpactOptions::default()
        };
        let output = run_impact(&options, &backend);
        assert_eq!(output.exit_code, EXIT_USAGE);
        assert!(output.stderr.is_empty());
        assert_eq!(
            output.stdout,
            "{\n  \"error\": \"pristine contract.exclude must be a list of non-empty strings\"\n}\n"
        );
    }

    #[test]
    fn resolved_graph_entry_supports_tests_only_and_threshold_exit() {
        let (touched, sources, edges) = sample();
        let graph = ImportGraph { sources, edges };
        let options = ImpactOptions {
            tests_only: true,
            ..ImpactOptions::default()
        };
        let output = run_impact_with_graph(&options, touched.clone(), graph.clone());
        assert_eq!(output.stdout, "tests/test_handler.py\n");
        let options = ImpactOptions {
            json: true,
            ..ImpactOptions::default()
        };
        let output = run_impact_with_graph(&options, touched.clone(), graph.clone());
        assert_eq!(output.exit_code, EXIT_CLEAN);
        assert!(output.stdout.contains("\"blast_radius_pct\": 40.0"));
        let options = ImpactOptions {
            max_blast_radius: Some(30),
            ..ImpactOptions::default()
        };
        let output = run_impact_with_graph(&options, touched, graph);
        assert_eq!(output.exit_code, EXIT_THRESHOLD_EXCEEDED);
        assert!(output.stdout.contains("exceeds max 30%"));
    }

    #[test]
    fn full_entry_combines_touched_and_workspace_files() {
        let temp = TestDir::new();
        let (touched, sources, edges) = absolute_sample(&temp);
        let files = sources.iter().cloned().collect::<Vec<_>>();
        let backend = FakeBackend::new(files, edges).with_root(temp.path().to_path_buf());
        let options = ImpactOptions {
            paths: vec![temp.path().join("pkg/core/base.py")],
            json: true,
            ..ImpactOptions::default()
        };
        let output = run_impact(&options, &backend);
        assert_eq!(output.exit_code, EXIT_CLEAN, "{}", output.stderr);
        assert!(
            output
                .stdout
                .contains(&format!("\"touched\": [\n    \"{}\"\n  ]", touched[0]))
        );
        assert!(output.stdout.contains("\"blast_radius_pct\": 40.0"));
    }

    #[test]
    fn changed_entry_uses_backend_changes() {
        let temp = TestDir::new();
        let (touched, sources, edges) = absolute_sample(&temp);
        let files = sources.iter().cloned().collect::<Vec<_>>();
        let backend = FakeBackend::new(files, edges)
            .with_changed(touched.clone())
            .with_root(temp.path().to_path_buf());
        let options = ImpactOptions {
            paths: vec![temp.path().to_path_buf()],
            changed: true,
            json: true,
            ..ImpactOptions::default()
        };
        let output = run_impact(&options, &backend);
        assert_eq!(output.exit_code, EXIT_CLEAN, "{}", output.stderr);
        assert!(
            output
                .stdout
                .contains(&format!("\"touched\": [\n    \"{}\"\n  ]", touched[0]))
        );
        assert_eq!(backend.discoveries.lock().expect("discovery log").len(), 2);
    }

    #[test]
    fn json_escapes_non_ascii_like_python() {
        let report = ImpactReport {
            touched: strings(&["é/\u{7f}/😀.py"]),
            ..ImpactReport::default()
        };
        let rendered = render_impact_json(&report);
        assert!(rendered.contains("\\u00e9/\\u007f/\\ud83d\\ude00.py"));
    }
}
