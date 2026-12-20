use std::path::Path;

use rustc_hash::FxHashMap;

use super::{cached, check_at_with_outcomes, imports, sections};
use crate::checks::composition::architecture_b::tests::support::{
    Finding, Severity, TempRepo, assert_locations, fixtures,
};
use crate::imports::rust_imports::extract_rust_imports;
use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::syntax::Language;
use crate::syntax::parsing::parse_file;

pub(in super::super) fn findings_with_cargo_home(
    repo: &TempRepo,
    directory: &str,
    path: &str,
    cargo_home: &Path,
) -> Vec<Finding> {
    let deps = sections::find_cargo_deps_with_cargo_home(directory, &repo.current, Some(cargo_home))
        .expect("fixture Cargo manifest");
    imports::findings(path, &deps, &repo.current, &FxHashMap::default())
}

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

#[test]
fn registry_lib_names_resolve_only_direct_locked_dependencies() {
    let mut repo = TempRepo::new("registry-lib-names");
    repo.writes(fixtures![
        "Cargo.toml" => "[workspace]\nmembers = [\"crates/app\"]\n\n[workspace.dependencies]\nexternal-pkg = \"1.2\"\n",
        "crates/app/Cargo.toml" =>
            "[package]\nname = \"demo\"\n\n[dependencies]\nexternal-pkg = { workspace = true }\n",
        "Cargo.lock" => concat!(
            "version = 3\n\n[[package]]\nname = \"external-pkg\"\nversion = \"1.2.3\"\n\n",
            "[[package]]\nname = \"transitive\"\nversion = \"1.0.0\"\n"
        ),
        "crates/app/src/lib.rs" => "use external_actual::Parser;\nuse transitive_native::Hidden;\n",
        "cargo-home/registry/src/index.test/external-pkg-1.2.3/Cargo.toml" =>
            "[package]\nname = \"external-pkg\"\nversion = \"1.2.3\"\n\n[lib]\nname = \"external_actual\"\n",
        "cargo-home/registry/src/index.test/transitive-1.0.0/Cargo.toml" =>
            "[package]\nname = \"transitive\"\nversion = \"1.0.0\"\n\n[lib]\nname = \"transitive_native\"\n"
    ]);
    let cargo_home = Path::new(&repo.current).join("cargo-home");
    let findings = findings_with_cargo_home(&repo, "crates/app/src", "crates/app/src/lib.rs", &cargo_home);
    assert_locations(&findings, &[("crates/app/src/lib.rs", 2, Severity::Warning)]);
}

#[test]
fn known_lib_names_work_without_lockfile_or_registry_cache() {
    let mut repo = TempRepo::new("known-lib-names");
    repo.writes(fixtures![
        "Cargo.toml" => concat!(
            "[package]\nname = \"demo\"\n\n[dependencies]\nlibcst = \"0.4\"\n",
            "rust-crypto = \"0.2\"\nrust-argon2 = \"1\"\n"
        ),
        "src/lib.rs" => "use libcst_native::Parser;\nuse crypto::Digest;\nuse argon2::Argon2;\n"
    ]);
    let cargo_home = Path::new(&repo.current).join("missing-cargo-home");
    assert!(findings_with_cargo_home(&repo, "src", "src/lib.rs", &cargo_home).is_empty());
}

#[test]
fn macro_declared_modules_are_local_but_unknown_crates_are_not() {
    let mut repo = TempRepo::new("macro-module-names");
    repo.write("Cargo.toml", "[package]\nname = \"demo\"\n");
    repo.write(
        "src/lib.rs",
        concat!(
            "cfg_has_atomic_u64! {\n    mod imp { pub struct Foo; }\n}\n",
            "define! {\n    pub mod static_macro { pub struct Bar; }\n}\n",
            "declare! { mod declared; }\nuse imp::Foo;\nuse static_macro::Bar;\n",
            "use declared::Foo;\nuse bogus_crate::Foo;\n"
        ),
    );
    assert_locations(&repo.findings(), &[("src/lib.rs", 11, Severity::Warning)]);
}

#[test]
fn cached_and_uncached_paths_match_on_path_attr_mod_decl() {
    let mut repo = TempRepo::new("path-attr-mod-parity");
    let source = "#[path = \"serde\"]\nmod local_alias;\nuse serde::Deserialize;\n";
    repo.write("Cargo.toml", "[package]\nname = \"demo\"\n");
    repo.write("src/lib.rs", source);
    let parsed =
        parse_file("src/lib.rs".to_string(), source.to_string(), Language::Rust, false).expect("parse fixture");
    let rust_imports = extract_rust_imports(&parsed.text, &parsed.tree);
    let mut checked = CheckedOutcome::new(Vec::new());
    checked.rust_dep_facts = Some(cached::extract_rust_dep_facts(&parsed, &rust_imports));
    checked.rust_imports = rust_imports;
    let mut outcomes = FxHashMap::default();
    outcomes.insert("src/lib.rs".to_string(), Outcome::checked(checked));
    let paths = vec!["src/lib.rs".to_string()];
    let uncached = check_at_with_outcomes(&paths, &repo.current, &FxHashMap::default());
    let cached_out = check_at_with_outcomes(&paths, &repo.current, &outcomes);
    assert_locations(&uncached, &[("src/lib.rs", 3, Severity::Warning)]);
    assert_eq!(cached_out, uncached);
}
