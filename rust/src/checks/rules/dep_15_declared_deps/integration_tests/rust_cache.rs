use super::{RustCase, check_rust_cases};
use crate::checks::composition::architecture_b::tests::support::{
    Severity, TempRepo, assert_cached_parity, assert_locations, cases, fixtures, rust_repo as repo,
};

static SOURCE_CASES: &[RustCase<'static>] = cases![
    "test-paths" => ("[package]\nname = \"demo\"\n\n[dev-dependencies]\nrand = \"0.8\"\n",
        fixtures![
            "tests/integration.rs" => "use rand::Rng;\n",
            "examples/demo.rs" => "use rand::Rng;\n",
            "benches/speed.rs" => "use rand::Rng;\n",
            "build.rs" => "use rand::Rng;\n",
            "src/helpers/unit_tests.rs" => "use rand::Rng;\n",
            "src/helpers/tests.rs" => "use rand::Rng;\n",
            "src/lib.rs" => concat!(
                "use rand::Rng;\n#[cfg(test)]\nmod tests {\n    use rand::SeedableRng;\n}\n",
                "#[test]\nfn checked() {\n    use rand::thread_rng;\n}\n"
            ),
        ],
        &[("src/lib.rs", 1, Severity::Error)],
    ),
    "not-test-scope" => (concat!(
            "[package]\nname = \"demo\"\n\n[dev-dependencies]\n",
            "rand = \"0.8\"\nserial_test = \"3\"\n"
        ),
        fixtures!["src/lib.rs" => concat!(
            "#[cfg(not(test))]\nmod production {\n    use rand::Rng;\n}\n",
            "#[cfg(feature = \"test-support\")]\nmod support {\n",
            "    use serial_test::serial;\n}\n"
        )],
        &[("src/lib.rs", 3, Severity::Error), ("src/lib.rs", 7, Severity::Error)],
    ),
    "no-uses" => ("[package]\nname = \"demo\"\n",
        fixtures![
            "src/lib.rs" => "// use rand::Rng;\npub fn helper() -> &'static str {\n    \"use rand::Rng\"\n}\n",
            "src/empty.rs" => "pub struct Empty;\n",
        ],
        &[],
    ),
    "aliases" => ("[package]\nname = \"demo\"\n\n[dependencies]\nserde = \"1\"\n",
        fixtures!["src/lib.rs" => "use ::rand::Rng;\nuse rand as rng;\nuse serde::{self, Serialize};\n"],
        &[("src/lib.rs", 1, Severity::Warning)],
    ),
    "fixtures" => ("[package]\nname = \"demo\"\n\n[dev-dependencies]\ntower = \"0.5\"\n",
        fixtures!["src/volumes_fixtures.rs" => "use tower::ServiceExt;\n"],
        &[],
    ),
    "generated" => ("[package]\nname = \"demo\"\n",
        fixtures!["src/generated.rs" => "// @generated\nuse rand::Rng;\npub fn value() {}\n"],
        &[],
    ),
];

#[test]
fn source_scopes_and_aliases() {
    check_rust_cases(SOURCE_CASES);
}

#[test]
fn ignores_missing_or_virtual_manifests() {
    let mut missing = TempRepo::new("missing-manifest");
    missing.write("src/lib.rs", "use rand::Rng;\n");
    assert!(missing.findings().is_empty());
    let mut virtual_root = TempRepo::new("virtual-manifest");
    virtual_root.writes(fixtures![
        "Cargo.toml" => "[workspace]\nmembers = []\n",
        "scripts/tool.rs" => "use rand::Rng;\n",
    ]);
    assert!(virtual_root.findings().is_empty());
}

#[test]
fn reuses_one_manifest_across_directories() {
    let repo = repo(
        "cache",
        "[package]\nname = \"demo\"\n\n[dependencies]\nserde = \"1\"\n",
        fixtures![
            "src/lib.rs" => "use serde::Serialize;\nuse rand::Rng;\n",
            "src/nested/mod.rs" => "use rand::SeedableRng;\n",
            "src/nested/deeper/mod.rs" => "use serde::Deserialize;\nuse tokio::runtime::Runtime;\n",
        ],
    );
    assert_locations(
        &repo.findings(),
        &[
            ("src/lib.rs", 2, Severity::Warning),
            ("src/nested/deeper/mod.rs", 2, Severity::Warning),
            ("src/nested/mod.rs", 1, Severity::Warning),
        ],
    );
}

#[test]
fn cached_rust_imports_match_full_reparse() {
    let repo = repo(
        "cached-outcomes",
        concat!(
            "[package]\nname = \"demo\"\n\n[dependencies]\nserde = \"1\"\n\n",
            "[dev-dependencies]\npretty_assertions = \"1\"\n"
        ),
        fixtures![
            "src/lib.rs" => "use serde::Serialize;\nuse pretty_assertions::assert_eq;\n",
            "src/local.rs" => "use missing::Thing;\nmod missing {}\n",
            "src/glob.rs" => "use missing::*;\n",
            "src/test_scope.rs" => "#[cfg(test)]\nmod tests {\n    use pretty_assertions::assert_eq;\n}\n",
        ],
    );
    let paths = repo.all_paths();
    let findings = repo.findings();
    assert_locations(&repo.findings(), &[("src/lib.rs", 2, Severity::Error)]);
    assert_cached_parity(&repo, &paths, findings);
}
