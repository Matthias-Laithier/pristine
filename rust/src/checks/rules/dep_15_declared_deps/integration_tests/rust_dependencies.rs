use super::{RustCase, check_rust_cases};
use crate::checks::composition::architecture_b::tests::support::{
    Severity, TempRepo, assert_locations, cases, fixtures, rust_repo as repo,
};

static DEPENDENCY_CASES: &[RustCase<'static>] = cases![
    "dedupe" => ("[package]\nname = \"demo\"\n\n[dependencies]\nserde = \"1\"\n",
        fixtures![
            "src/random.rs" => "use rand::Rng;\nuse rand::SeedableRng;\nuse serde::Serialize;\nuse rand::seq::SliceRandom;\n",
            "src/other.rs" => "use rand::Rng;\n",
        ],
        &[
            ("src/other.rs", 1, Severity::Warning),
            ("src/random.rs", 1, Severity::Warning),
        ],
    ),
    "overlap" => (concat!(
            "[package]\nname = \"demo\"\n\n[dependencies]\nserde = \"1\"\n\n",
            "[dev-dependencies]\nserde = \"1\"\n"
        ),
        fixtures!["src/lib.rs" => "use serde::Serialize;\n"],
        &[],
    ),
    "own-crates" => ("[package]\nname = \"demo-app\"\n\n[lib]\nname = \"demo_api\"\n",
        fixtures!["src/lib.rs" => concat!(
            "use std::fmt;\nuse core::fmt::Debug;\nuse alloc::vec::Vec;\n",
            "use proc_macro::TokenStream;\nuse test::Bencher;\nuse crate::inner::Thing;\n",
            "use self::helper::help;\nuse super::parent::Parent;\n",
            "use demo_app::api;\nuse demo_api::service;\n"
        )],
        &[],
    ),
    "local-modules" => ("[package]\nname = \"demo\"\n\n[dependencies]\nserde = \"1\"\n",
        fixtures![
            "src/main.rs" => concat!(
                "mod pty_session;\nmod server;\nuse pty_session::Spawn;\n",
                "use server::{Controller, Outbound};\nuse serde::Deserialize;\n"
            ),
            "src/pty_session.rs" => "pub struct Spawn;\n",
            "src/server.rs" => concat!(
                "pub struct Controller;\npub struct Outbound;\n",
                "mod win_pipe {\n    pub struct Listener;\n}\npub use win_pipe::Listener;\n"
            ),
        ],
        &[],
    ),
    "local-names" => ("[package]\nname = \"demo\"\n\n[dependencies]\nserde = \"1\"\n",
        fixtures![
            "src/sql.rs" => concat!(
                "macro_rules! volume_columns {\n    () => { \"id\" };\n}\n",
                "pub(crate) use volume_columns;\nuse volume_columns::value;\n"
            ),
            "src/events.rs" => concat!(
                "use serde::Deserialize;\nuse serde::de::history_event;\n",
                "pub fn read() -> history_event::Event {\n",
                "    use history_event::Event as E;\n    E::default()\n}\n"
            ),
        ],
        &[],
    ),
    "glob-scope" => (concat!(
            "[package]\nname = \"demo\"\n\n[dependencies]\nserde = \"1\"\nkairos_api = \"1\"\n\n",
            "[dev-dependencies]\nproptest = \"1\"\n"
        ),
        fixtures![
            "src/limits/commands.rs" => concat!(
                "use super::*;\nuse command::Attributes;\nuse proptest::prelude::*;\n",
                "pub fn check() -> Attributes { Attributes }\n"
            ),
            "src/limits/mod.rs" => "pub mod commands;\nuse kairos_api::command;\npub use commands::*;\n",
        ],
        &[("src/limits/commands.rs", 3, Severity::Error)],
    ),
    "glob-crate" => ("[package]\nname = \"demo\"\n\n[dependencies]\nserde = \"1\"\n",
        fixtures![
            "src/lib.rs" => "use serde::*;\nuse missing_crate::*;\nuse missing_crate::Thing;\nuse mystery::Other;\n",
            "src/plain.rs" => "use mystery::Other;\n",
        ],
        &[("src/plain.rs", 1, Severity::Warning)],
    ),
];

fn assert_severity_messages(repo: &TempRepo) {
    let messages = repo.messages();
    assert!(messages[0].contains("dev dependency 'pretty_assertions'"));
    assert!(messages[1].contains("build dependency 'cc'"));
    assert!(messages[2].contains("undeclared Rust crate 'rand'"));
}

#[test]
fn flags_dev_build_and_undeclared_crates() {
    let repo = repo(
        "severities",
        concat!(
            "[package]\nname = \"demo-app\"\n\n[lib]\nname = \"demo\"\n\n",
            "[dependencies]\nserde = \"1\"\nasync-trait = \"0.1\"\n\n",
            "[dev-dependencies]\npretty_assertions = \"1\"\n\n",
            "[build-dependencies]\ncc = \"1\"\n"
        ),
        fixtures!["src/lib.rs" => concat!(
            "use serde::Serialize;\nuse async_trait::async_trait;\n",
            "use pretty_assertions::assert_eq;\nuse cc::Build;\nuse rand::Rng;\n",
            "use demo::Thing;\nuse std::fmt;\n"
        )],
    );
    assert_locations(
        &repo.findings(),
        &[
            ("src/lib.rs", 3, Severity::Error),
            ("src/lib.rs", 4, Severity::Warning),
            ("src/lib.rs", 5, Severity::Warning),
        ],
    );
    assert_severity_messages(&repo);
}

#[test]
fn dependency_scopes() {
    check_rust_cases(DEPENDENCY_CASES);
    let case = DEPENDENCY_CASES.last().expect("glob case");
    let mut repo = repo(case.0, case.1, &case.2[..1]);
    assert!(repo.findings().is_empty());
    repo.write(case.2[1].0, case.2[1].1);
    assert_locations(&repo.findings(), case.3);
}
