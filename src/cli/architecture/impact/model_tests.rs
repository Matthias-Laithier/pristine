use super::*;
use crate::cli::architecture::impact::model::round_one;
use crate::cli::architecture::test_support::{edge, impact_sample, strings};

#[test]
fn computes_transitive_blast_radius_features_and_tests() {
    let (touched, sources, edges) = impact_sample();
    let report = compute_impact(&touched, &sources, &edges);
    assert_eq!(report.touched, strings(&["pkg/core/base.py"]));
    assert_eq!(report.direct_dependents, strings(&["pkg/services/worker.py"]));
    let transitive = strings(&["pkg/api/handler.py", "pkg/services/worker.py"]);
    assert_eq!(report.transitive_dependents, transitive);
    assert_eq!((report.total_production_files, report.blast_radius_pct), (5, 40.0));
    let features = strings(&["pkg/api", "pkg/core", "pkg/services"]);
    assert_eq!(report.affected_features, features);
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
    assert_eq!(round_one(0.05), 0.1);
    assert_eq!(round_one(0.15), 0.1);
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
        affected_features: strings(&["."]),
        ..ImpactReport::default()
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
        total_production_files: 1,
        affected_features: strings(&["."]),
        ..ImpactReport::default()
    };
    let text = render_impact_text(&report, None);
    assert_eq!(
        text,
        "Impact analysis\ntouched: 1\n  - a.py\ndirect dependents: 0\ntransitive dependents: 0 / 1 production files (0.0%)\naffected features: .\naffected tests: 0\nglobal impact: no\n"
    );
    assert_eq!(
        render_impact_json(&report),
        concat!(
            "{\n  \"touched\": [\n    \"a.py\"\n  ],\n",
            "  \"direct_dependents\": [],\n",
            "  \"transitive_dependents\": [],\n",
            "  \"transitive_dependent_count\": 0,\n",
            "  \"total_production_files\": 1,\n",
            "  \"blast_radius_pct\": 0.0,\n",
            "  \"affected_features\": [\n    \".\"\n  ],\n",
            "  \"affected_tests\": [],\n",
            "  \"global_impact\": false\n}\n"
        )
    );
}

#[test]
fn identifies_global_config_env_tsconfig_and_migration_paths() {
    let global = [
        "pyproject.toml",
        "package.json",
        "pristine.toml",
        "conftest.py",
        "Makefile",
        ".env.local",
        "tsconfig.base.json",
        "migrations/0001.sql",
        "pkg/Alembic/0001.sql",
    ];
    for path in global {
        assert!(is_global_impact_path(path), "{path}");
    }
    let local = [
        "tests/test_config.py",
        "migrations/test_migration.py",
        "src/app.py",
        "tsconfig.base.JSON",
    ];
    for path in local {
        assert!(!is_global_impact_path(path), "{path}");
    }
}
