use super::*;
use crate::cli::architecture::impact::model::ImpactOptions;
use crate::cli::architecture::test_support::{FakeBackend, TestDir, absolute_impact_sample, impact_sample, strings};
use crate::cli::architecture::types::{EXIT_CLEAN, EXIT_THRESHOLD_EXCEEDED, EXIT_UNRESOLVED, EXIT_USAGE, ImportGraph};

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
    let paths = vec![temp.path().to_path_buf()];
    let options = ImpactOptions {
        paths,
        changed: true,
        ..Default::default()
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
    let paths = vec![temp.path().join("app.py")];
    let options = ImpactOptions {
        paths,
        json: true,
        ..Default::default()
    };
    let output = run_impact(&options, &FakeBackend::new(Vec::new(), Vec::new()));
    assert_eq!(output.exit_code, EXIT_USAGE);
    assert!(output.stderr.is_empty());
    let expected = "{\n  \"error\": \"pristine contract.exclude must be a list of non-empty strings\"\n}\n";
    assert_eq!(output.stdout, expected);
}

#[test]
fn resolved_graph_entry_supports_tests_only_and_threshold_exit() {
    let (touched, sources, edges) = impact_sample();
    let graph = ImportGraph { sources, edges };
    let tests_only = ImpactOptions {
        tests_only: true,
        ..Default::default()
    };
    let output = run_impact_with_graph(&tests_only, touched.clone(), graph.clone());
    assert_eq!(output.stdout, "tests/test_handler.py\n");
    let json = ImpactOptions {
        json: true,
        ..Default::default()
    };
    let output = run_impact_with_graph(&json, touched.clone(), graph.clone());
    assert_eq!(output.exit_code, EXIT_CLEAN);
    assert!(output.stdout.contains("\"blast_radius_pct\": 40.0"));
    let threshold = ImpactOptions {
        max_blast_radius: Some(30),
        ..Default::default()
    };
    let output = run_impact_with_graph(&threshold, touched, graph);
    assert_eq!(output.exit_code, EXIT_THRESHOLD_EXCEEDED);
    assert!(output.stdout.contains("exceeds max 30%"));
}

#[test]
fn full_entry_combines_touched_and_workspace_files() {
    let temp = TestDir::new();
    let (touched, sources, edges) = absolute_impact_sample(&temp);
    let files = sources.iter().cloned().collect::<Vec<_>>();
    let mut backend = FakeBackend::new(files, edges);
    backend.root = temp.path().to_path_buf();
    let paths = vec![temp.path().join("pkg/core/base.py")];
    let options = ImpactOptions {
        paths,
        json: true,
        ..Default::default()
    };
    let output = run_impact(&options, &backend);
    assert_eq!(output.exit_code, EXIT_CLEAN, "{}", output.stderr);
    let heading = format!("\"touched\": [\n    \"{}\"\n  ]", touched[0]);
    assert!(output.stdout.contains(&heading));
    assert!(output.stdout.contains("\"blast_radius_pct\": 40.0"));
}

#[test]
fn changed_entry_uses_backend_changes() {
    let temp = TestDir::new();
    let (touched, sources, edges) = absolute_impact_sample(&temp);
    let files = sources.iter().cloned().collect::<Vec<_>>();
    let mut backend = FakeBackend::new(files, edges);
    backend.changed = Some(touched.clone());
    backend.root = temp.path().to_path_buf();
    let paths = vec![temp.path().to_path_buf()];
    let options = ImpactOptions {
        paths,
        changed: true,
        json: true,
        ..Default::default()
    };
    let output = run_impact(&options, &backend);
    assert_eq!(output.exit_code, EXIT_CLEAN, "{}", output.stderr);
    let heading = format!("\"touched\": [\n    \"{}\"\n  ]", touched[0]);
    assert!(output.stdout.contains(&heading));
    assert_eq!(backend.discoveries.lock().expect("discovery log").len(), 2);
}

#[test]
fn json_escapes_non_ascii_like_python() {
    let report = ImpactReport {
        touched: strings(&["é/\u{7f}/😀.py"]),
        ..ImpactReport::default()
    };
    assert!(render_impact_json(&report).contains("\\u00e9/\\u007f/\\ud83d\\ude00.py"));
}
