use super::*;
use crate::checks::testing::suite_b::test_support::{
    exempt_files, graph, graph_paths, inline_rust_body, python_body, rust_body, script_body,
};
use crate::imports::edges::ImportEdge;

fn flagged(files: &[(&str, &str)], edges: &[(&str, &str)]) -> Vec<String> {
    let mut found = Vec::new();
    for finding in evaluate(&graph_paths(files), &graph(files, edges)) {
        found.push(finding.path);
    }
    found
}

#[test]
fn flags_only_modules_unreachable_from_tests() {
    let tested = format!("from src.transitive import tr_0\n{}", python_body("tested"));
    let (transitive, orphan) = (python_body("tr"), python_body("orphan"));
    let test = "from src.tested import tested_0\ndef test_ok() -> None:\n    assert tested_0() == 0\n";
    let files = [
        ("src/__init__.py", ""),
        ("src/tested.py", tested.as_str()),
        ("src/transitive.py", transitive.as_str()),
        ("src/untested.py", orphan.as_str()),
        ("tests/test_app.py", test),
    ];
    let edges = [
        ("tests/test_app.py", "src/tested.py"),
        ("src/tested.py", "src/transitive.py"),
    ];
    let findings = evaluate(&graph_paths(&files), &graph(&files, &edges));
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].path, "src/untested.py");
    assert_eq!((findings[0].line, findings[0].severity), (1, Severity::Warning));
    assert_eq!(findings[0].message, MESSAGE);
}

#[test]
fn follows_script_edges_and_partitions_ecosystems() {
    let covered = format!("import {{ helper0 }} from './helper';\n{}", script_body("cov"));
    let (helper, orphan) = (script_body("helper"), script_body("orphan"));
    let files = [
        ("src/covered.ts", covered.as_str()),
        ("src/helper.ts", helper.as_str()),
        ("src/orphan.ts", orphan.as_str()),
        (
            "tests/app.test.ts",
            "import { cov0 } from '../src/covered';\nexport const check = cov0;\n",
        ),
    ];
    let edges = [
        ("tests/app.test.ts", "src/covered.ts"),
        ("src/covered.ts", "src/helper.ts"),
    ];
    assert_eq!(flagged(&files, &edges), ["src/orphan.ts"]);
    let (python, script) = (python_body("py"), script_body("ts"));
    let app = [
        ("src/app.py", python.as_str()),
        ("web/app.ts", script.as_str()),
        (
            "tests/test_app.py",
            "from src.app import py_0\ndef test_py() -> None:\n    assert py_0() == 0\n",
        ),
    ];
    assert!(flagged(&app, &[("tests/test_app.py", "src/app.py")]).is_empty());
}

#[test]
fn exempts_small_barrels_types_migrations_stories_and_generated_files() {
    let files = exempt_files();
    let borrowed: Vec<(&str, &str)> = files.iter().map(|(path, text)| (*path, text.as_str())).collect();
    let edges = [
        ("tests/test_covered.py", "src/covered.py"),
        ("web/covered.test.ts", "web/covered.ts"),
    ];
    assert!(flagged(&borrowed, &edges).is_empty());
}

#[test]
fn follows_dash_m_parent_inits_and_package_main() {
    let test = concat!(
        "import sys\n",
        "from pkg.sub.mod import mod_0\n",
        "CMD = (sys.executable, \"-m\", \"pkg\")\n",
        "def test_ok() -> None:\n",
        "    assert mod_0() == 0\n",
    );
    let files = [
        ("pkg/__init__.py", python_body("init")),
        ("pkg/boot.py", python_body("boot")),
        ("pkg/sub/__init__.py", String::new()),
        ("pkg/sub/mod.py", python_body("mod")),
        ("pkg/__main__.py", python_body("main")),
        ("pkg/cli.py", python_body("cli")),
        ("tests/test_pkg.py", test.to_string()),
    ];
    let borrowed: Vec<(&str, &str)> = files.iter().map(|(path, text)| (*path, text.as_str())).collect();
    let edges = [
        ("tests/test_pkg.py", "pkg/sub/mod.py"),
        ("pkg/__init__.py", "pkg/boot.py"),
        ("pkg/__main__.py", "pkg/cli.py"),
    ];
    assert!(flagged(&borrowed, &edges).is_empty());
}

#[test]
fn treats_rust_inline_tests_as_reachability_roots() {
    let (inline, helper, orphan) = (inline_rust_body(), rust_body("helper"), rust_body("orphan"));
    let (python, script) = (python_body("py"), script_body("ts"));
    let files = [
        ("src/inline.rs", inline.as_str()),
        ("src/helper.rs", helper.as_str()),
        ("src/orphan.rs", orphan.as_str()),
        ("src/orphan.py", python.as_str()),
        ("web/orphan.ts", script.as_str()),
    ];
    assert_eq!(
        flagged(&files, &[("src/inline.rs", "src/helper.rs")]),
        ["src/orphan.rs"]
    );
}

#[test]
fn rust_tests_do_not_complete_the_python_script_pair() {
    let (inline, rust, python, script) = (
        inline_rust_body(),
        rust_body("rust"),
        python_body("py"),
        script_body("ts"),
    );
    let files = [
        ("src/inline.rs", inline.as_str()),
        ("src/orphan.rs", rust.as_str()),
        ("src/orphan.py", python.as_str()),
        ("web/orphan.ts", script.as_str()),
        ("tests/test_app.py", "def test_ok() -> None:\n    assert True\n"),
    ];
    assert_eq!(flagged(&files, &[]), ["src/orphan.py", "src/orphan.rs"]);
}

#[test]
fn exempts_non_production_cargo_files() {
    let (inline, body, orphan) = (inline_rust_body(), rust_body("cargo"), rust_body("orphan"));
    let files = [
        ("src/inline.rs", inline.as_str()),
        ("benches/bench.rs", body.as_str()),
        ("examples/demo.rs", body.as_str()),
        ("build.rs", body.as_str()),
        ("src/testutil.rs", body.as_str()),
        ("src/test_helpers/mod.rs", body.as_str()),
        ("src/test_util.rs", body.as_str()),
        ("src/test_utils.rs", body.as_str()),
        ("src/testing.rs", body.as_str()),
        ("src/orphan.rs", orphan.as_str()),
    ];
    assert_eq!(flagged(&files, &[]), ["src/orphan.rs"]);
}

#[test]
fn follows_rust_module_edges_and_exempts_test_support() {
    let (inline, helper, orphan, support) = (
        inline_rust_body(),
        rust_body("helper"),
        rust_body("orphan"),
        rust_body("support"),
    );
    let files = [
        ("src/inline.rs", inline.as_str()),
        ("src/helper.rs", helper.as_str()),
        ("src/orphan.rs", orphan.as_str()),
        ("src/custom_tests.rs", support.as_str()),
        ("src/tests.rs", support.as_str()),
        ("src/tests_support.rs", support.as_str()),
        ("src/test_support.rs", support.as_str()),
    ];
    let mut reach = graph(&files, &[]);
    reach
        .rust_mod_edges
        .push(ImportEdge::new("src/inline.rs", "src/helper.rs", 1));
    let mut found = Vec::new();
    for finding in evaluate(&graph_paths(&files), &reach) {
        found.push(finding.path);
    }
    assert_eq!(found, ["src/orphan.rs"]);
}
