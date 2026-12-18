use super::super::super::tests::support::{Severity, TempRepo, assert_locations};

#[test]
fn workspace_path_dependencies_use_target_lib_names() {
    let mut repo = TempRepo::new("workspace-lib-names");
    repo.writes(fixtures![
        "Cargo.toml" => concat!(
            "[workspace]\nmembers = [\"crates/app\"]\n\n[workspace.dependencies]\n",
            "ruff_annotate_snippets = { path = \"crates/ruff_annotate_snippets\" }\n",
            "unix_runtime = { path = \"crates/unix_runtime\" }\n",
            "windows_dev = { path = \"crates/windows_dev\" }\n"
        ),
        "crates/app/Cargo.toml" => concat!(
            "[package]\nname = \"app\"\n\n[dependencies]\n",
            "ruff_annotate_snippets = { workspace = true }\n\n",
            "[target.'cfg(unix)'.dependencies]\nunix_runtime = { workspace = true }\n\n",
            "[target.'cfg(windows)'.dev-dependencies]\nwindows_dev = { workspace = true }\n"
        ),
        "crates/app/src/lib.rs" => concat!(
            "use annotate_snippets::Marker;\nuse unix_runtime_actual::Runtime;\n",
            "use windows_testing::Dev;\n"
        ),
        "crates/ruff_annotate_snippets/Cargo.toml" =>
            "[package]\nname = \"ruff-annotate-snippets\"\n\n[lib]\nname = \"annotate_snippets\"\n",
        "crates/unix_runtime/Cargo.toml" =>
            "[package]\nname = \"unix-runtime\"\n\n[lib]\nname = \"unix_runtime_actual\"\n",
        "crates/windows_dev/Cargo.toml" =>
            "[package]\nname = \"windows-dev\"\n\n[lib]\nname = \"windows_testing\"\n"
    ]);
    let findings = repo.findings();
    assert_locations(&findings, &[("crates/app/src/lib.rs", 3, Severity::Error)]);
    assert!(findings[0].message.contains("dev dependency 'windows_testing'"));
}

#[test]
fn function_local_imports_resolve_file_and_sibling_modules() {
    let mut repo = TempRepo::new("local-module-roots");
    repo.write("Cargo.toml", "[package]\nname = \"demo\"\n");
    repo.writes(fixtures![
        "src/lib.rs" => concat!(
            "use crate::runtime::{scheduler, task};\nuse crate::runtime::scheduler as sched;\n",
            "mod declared;\nfn run() {\n    use scheduler::Context;\n    use task::trace::Trace;\n",
            "    use sched::Context as SchedContext;\n    use declared::Thing;\n    use sibling::Thing;\n",
            "    use child::Thing;\n    use missing::Thing;\n}\n"
        ),
        "src/runtime.rs" => "",
        "src/declared.rs" => "",
        "src/sibling.rs" => "",
        "src/child/mod.rs" => ""
    ]);
    assert_locations(&repo.findings(), &[("src/lib.rs", 11, Severity::Warning)]);
}

#[test]
fn test_helper_paths_are_exempt() {
    let mut repo = TempRepo::new("test-helper-paths");
    repo.write(
        "Cargo.toml",
        "[package]\nname = \"demo\"\n\n[dev-dependencies]\nrand = \"0.8\"\n",
    );
    repo.writes(fixtures![
        "src/test_helpers/tracing_helpers.rs" => "use rand::Rng;\n",
        "src/test_util/helpers.rs" => "use rand::Rng;\n",
        "src/test_utils/helpers.rs" => "use rand::Rng;\n",
        "src/testing/helpers.rs" => "use rand::Rng;\n",
        "src/benches/speed.rs" => "use rand::Rng;\n",
        "src/examples/demo.rs" => "use rand::Rng;\n",
        "src/testutil.rs" => "use rand::Rng;\n",
        "src/test_util.rs" => "use rand::Rng;\n",
        "src/test_utils.rs" => "use rand::Rng;\n",
        "src/test_helpers.rs" => "use rand::Rng;\n",
        "src/testing.rs" => "use rand::Rng;\n",
        "src/lib.rs" => "use rand::Rng;\n"
    ]);
    assert_locations(&repo.findings(), &[("src/lib.rs", 1, Severity::Error)]);
}
