use std::path::Path;

use crate::checks::composition::architecture_b::tests::support::{
    Severity, TempRepo, assert_cached_parity, assert_locations, fixtures,
};

#[test]
fn scripts_cached_tsconfig_aliases_and_nested_package_inheritance() {
    let mut repo = TempRepo::new("scripts-cache-boundaries");
    repo.writes(fixtures![
        "package.json" => "{\"dependencies\": {\"lodash\": \"^4\"}}",
        "tsconfig.json" => "{\"compilerOptions\": {\"paths\": {\"@/*\": [\"packages/web/src/*\"]}}}",
        "packages/web/package.json" => "{\"dependencies\": {\"react\": \"^19\"}, \"devDependencies\": {\"vitest\": \"^2\"}}",
        "packages/web/src/a/view.tsx" => concat!(
            "import React from \"react\";\nimport _ from \"lodash\";\n",
            "import { util } from \"@/b/util\";\nexport const v = [React, _, util];\n"
        ),
        "packages/web/src/b/util.ts" => "import { expect } from \"vitest\";\nexport const util = expect;\n",
        "nested/.git/HEAD" => "ref: refs/heads/main\n",
        "nested/src/index.ts" => "import anything from \"undeclared\";\nexport const x = anything;\n"
    ]);
    let paths = repo.all_paths();
    let findings = repo.findings();
    assert_locations(&findings, &[("packages/web/src/b/util.ts", 1, Severity::Error)]);
    assert_cached_parity(&repo, &paths, findings);
}

#[test]
fn python_nested_pyproject_and_git_boundary_caching() {
    let mut repo = TempRepo::new("python-cache-boundaries");
    repo.writes(fixtures![
        "pyproject.toml" => "[project]\nname = \"demo\"\ndependencies = [\"httpx\"]\n[dependency-groups]\ndev = [\"pytest\"]\n",
        "demo/sub1/a.py" => "import httpx\nimport anyio\n",
        "demo/sub2/b.py" => "import pytest\nimport mystery_pkg\n",
        "nested/.git/HEAD" => "ref: refs/heads/main\n",
        "nested/app/c.py" => "import pytest\nimport mystery_pkg\n"
    ]);
    let paths = repo.all_paths();
    let findings = repo.findings();
    assert_locations(
        &findings,
        &[
            ("demo/sub2/b.py", 1, Severity::Error),
            ("demo/sub2/b.py", 2, Severity::Warning),
        ],
    );
    assert_cached_parity(&repo, &paths, findings);
}

fn workspace_boundary_repo() -> TempRepo {
    let mut repo = TempRepo::new("workspace-boundaries");
    repo.writes(fixtures![
        "Cargo.toml" => "[workspace]\nmembers = [\"crates/a\", \"crates/b\"]\n\n[workspace.dependencies]\nserde = \"1\"\n",
        "crates/a/Cargo.toml" => "[package]\nname = \"crate-a\"\n\n[dependencies]\nserde = { workspace = true }\nmissing_ws = { workspace = true }\n",
        "crates/a/src/sub1/mod.rs" => "use serde::Serialize;\nuse missing_ws::Thing;\n",
        "crates/a/src/sub2/mod.rs" => "use serde::Deserialize;\nuse undeclared::Other;\n",
        "crates/b/Cargo.toml" => "[package]\nname = \"crate-b\"\n\n[dependencies]\nserde = { workspace = true }\n\n[dev-dependencies]\nrand = \"0.8\"\n",
        "crates/b/src/nested/mod.rs" => "use serde::Serialize;\nuse rand::Rng;\n",
        "nested/.git/HEAD" => "ref: refs/heads/main\n",
        "nested/crates/iso/Cargo.toml" => "[package]\nname = \"iso\"\n\n[dependencies]\nmissing_ws = { workspace = true }\n",
        "nested/crates/iso/src/lib.rs" => "use missing_ws::Thing;\n"
    ]);
    repo
}

#[test]
fn workspace_boundaries_and_multi_member_cache_preserve_verification() {
    let repo = workspace_boundary_repo();
    let paths = repo.all_paths();
    let findings = repo.findings();
    assert_locations(
        &findings,
        &[
            ("crates/a/src/sub1/mod.rs", 2, Severity::Error),
            ("crates/a/src/sub2/mod.rs", 2, Severity::Warning),
            ("crates/b/src/nested/mod.rs", 2, Severity::Error),
        ],
    );
    assert!(findings[0].message.contains("[workspace.dependencies]"));
    assert_cached_parity(&repo, &paths, findings);
}

#[test]
fn cached_outcomes_preserve_sibling_modules_and_unlisted_workspace() {
    let mut repo = TempRepo::new("cached-siblings-workspace");
    repo.writes(fixtures![
        "Cargo.toml" => "[workspace]\nmembers = [\"crates/app\"]\n\n[workspace.dependencies]\nserde = \"1\"\n",
        "crates/app/Cargo.toml" => concat!(
            "[package]\nname = \"app\"\n\n[dependencies]\n",
            "serde = { workspace = true }\nghost = { workspace = true }\n\n",
            "[dev-dependencies]\nrand = \"0.8\"\n"
        ),
        "crates/app/src/sibling.rs" => "pub struct Thing;\n",
        "crates/app/src/clean.rs" => concat!(
            "mod sibling;\nuse serde::Serialize;\nuse sibling::Thing;\n",
            "#[cfg(test)]\nmod tests {\n    use rand::Rng;\n}\n"
        ),
        "crates/app/src/broken.rs" => "use ghost::Missing;\n"
    ]);
    let paths = repo.all_paths();
    let findings = repo.findings();
    assert_locations(&findings, &[("crates/app/src/broken.rs", 1, Severity::Error)]);
    assert!(findings[0].message.contains("[workspace.dependencies]"));
    assert_cached_parity(&repo, &paths, findings);
}

#[test]
fn lazy_registry_resolves_dev_and_runtime_lib_names() {
    let mut repo = TempRepo::new("lazy-registry-dev-and-runtime");
    repo.writes(fixtures![
        "Cargo.toml" => "[package]\nname = \"demo\"\n\n[dependencies]\nruntime-pkg = \"1.0\"\n\n[dev-dependencies]\ndev-pkg = \"2.0\"\n",
        "Cargo.lock" => "version = 3\n\n[[package]]\nname = \"runtime-pkg\"\nversion = \"1.0.0\"\n\n[[package]]\nname = \"dev-pkg\"\nversion = \"2.0.0\"\n",
        "src/lib.rs" => "use runtime_actual::Client;\nuse dev_actual::Harness;\n",
        "cargo-home/registry/src/index.test/runtime-pkg-1.0.0/Cargo.toml" => "[package]\nname = \"runtime-pkg\"\nversion = \"1.0.0\"\n\n[lib]\nname = \"runtime_actual\"\n",
        "cargo-home/registry/src/index.test/dev-pkg-2.0.0/Cargo.toml" => "[package]\nname = \"dev-pkg\"\nversion = \"2.0.0\"\n\n[lib]\nname = \"dev_actual\"\n"
    ]);
    let cargo_home = Path::new(&repo.current).join("cargo-home");
    let findings = super::rust::tests::findings_with_cargo_home(&repo, "src", "src/lib.rs", &cargo_home);
    assert_locations(&findings, &[("src/lib.rs", 2, Severity::Error)]);
    assert!(findings[0].message.contains("dev dependency 'dev_actual'"));
}
