use super::{RustCase, check_rust_cases};
use crate::checks::composition::architecture_b::tests::support::{
    Severity, assert_locations, cases, fixtures, rust_repo as repo,
};

static MANIFEST_CASES: &[RustCase<'static>] = cases![
    "no-workspace-root" => ("[package]\nname = \"solo\"\n\n[dependencies]\nserde = { workspace = true }\n",
        fixtures!["src/lib.rs" => "use serde::Serialize;\n"],
        &[],
    ),
    "array-lib" => ("[package]\nname = \"packaged\"\n\n[[lib]]\nname = \"exposed\"\n",
        fixtures!["src/lib.rs" => "use exposed::api;\nuse packaged::other;\n"],
        &[],
    ),
    "hyphens" => ("[package]\nname = \"my-crate\"\n\n[dependencies]\nasync-trait = \"0.1\"\nserde-json = \"1\"\n",
        fixtures!["src/lib.rs" => "use async_trait::async_trait;\nuse serde_json::Value;\nuse my_crate::util;\n"],
        &[],
    ),
    "targets" => (concat!(
            "[package]\nname = \"platform\"\n\n",
            "[target.'cfg(unix)'.dependencies]\nlibc = \"0.2\"\n\n",
            "[target.'cfg(windows)'.dev-dependencies]\nwinapi = \"0.3\"\n"
        ),
        fixtures!["src/lib.rs" => "use libc::c_int;\nuse winapi::shared;\n"],
        &[("src/lib.rs", 2, Severity::Error)],
    ),
    "nearest" => ("[package]\nname = \"root\"\n\n[dependencies]\nserde = \"1\"\n",
        fixtures![
            "src/main.rs" => "use serde::Serialize;\nuse axum::Router;\n",
            "crates/api/Cargo.toml" => "[package]\nname = \"api\"\n\n[dependencies]\naxum = \"0.7\"\n",
            "crates/api/src/lib.rs" => "use axum::Router;\nuse serde::Serialize;\n",
        ],
        &[
            ("crates/api/src/lib.rs", 2, Severity::Warning),
            ("src/main.rs", 2, Severity::Warning),
        ],
    ),
    "path-deps" => ("[package]\nname = \"demo\"\n\n[dependencies]\nmistralai-vibefs = { path = \"sdk\" }\n",
        fixtures![
            "src/lib.rs" => "use vibefs::VibeFS;\nuse mistralai_vibefs::VibeFS as Other;\n",
            "sdk/Cargo.toml" => "[package]\nname = \"mistralai-vibefs\"\n\n[lib]\nname = \"vibefs\"\n",
            "sdk/src/lib.rs" => "pub struct VibeFS;\n",
        ],
        &[("src/lib.rs", 2, Severity::Warning)],
    ),
];

#[test]
fn manifest_variants() {
    check_rust_cases(MANIFEST_CASES);
}

#[test]
fn verifies_workspace_inheritance() {
    let mut repo = repo(
        "workspace",
        "[workspace]\nmembers = [\"crates/core\"]\n\n[workspace.dependencies]\nserde = \"1\"\n",
        &[],
    );
    repo.writes(fixtures![
        "crates/core/Cargo.toml" => concat!(
            "[package]\nname = \"core-lib\"\n\n[dependencies]\n",
            "serde = { workspace = true }\nmissing = { workspace = true }\n"
        ),
        "crates/core/src/lib.rs" => "use serde::Serialize;\nuse missing::Thing;\n",
    ]);
    assert_locations(&repo.findings(), &[("crates/core/src/lib.rs", 2, Severity::Error)]);
    assert!(repo.messages()[0].contains("[workspace.dependencies]"));
}
