use serde_json::{Map, Value};

use crate::project::automation::{CHECK_ID, fast_gate};
use crate::project::commands::shell::program_calls;
use crate::project::repository::loading::Project;
use crate::project::repository::manifests::{Manifest, cargo_lints, table};
use crate::project::repository::tools::{Ecosystem, first_positional};
use crate::reports::findings::{Finding, Severity};

pub fn fmt_check(arguments: &[String]) -> bool {
    first_positional(arguments) == Some("fmt") && arguments.iter().any(|argument| argument == "--check")
}
pub fn clippy_denies_warnings(arguments: &[String]) -> bool {
    if first_positional(arguments) != Some("clippy") {
        return false;
    }
    let Some(separator) = arguments.iter().position(|argument| argument == "--") else {
        return false;
    };
    let rustflags = &arguments[separator + 1..];
    rustflags
        .iter()
        .any(|argument| argument == "-Dwarnings" || argument == "--deny=warnings")
        || rustflags
            .windows(2)
            .any(|pair| (pair[0].as_str() == "-D" || pair[0].as_str() == "--deny") && pair[1].as_str() == "warnings")
}
pub fn lint_tables(manifest: &Manifest) -> Map<String, Value> {
    cargo_lints(&manifest.settings)
}
pub fn has_lint_configuration(manifest: &Manifest) -> bool {
    let lints = lint_tables(manifest);
    lints.contains_key("rust") || lints.contains_key("clippy")
}
fn denies_warnings(value: Option<&Value>) -> bool {
    let level = match value {
        Some(Value::String(level)) => Some(level.as_str()),
        Some(Value::Object(options)) => options.get("level").and_then(Value::as_str),
        _ => None,
    };
    level.is_some_and(|level| level == "deny" || level == "forbid")
}
fn lints_deny_warnings(manifest: &Manifest) -> bool {
    let lints = lint_tables(manifest);
    let rust = table(&lints, "rust");
    let clippy = table(&lints, "clippy");
    denies_warnings(rust.get("warnings"))
        || denies_warnings(clippy.get("warnings"))
        || denies_warnings(clippy.get("all"))
}
fn clippy_arguments(command: &str) -> impl Iterator<Item = Vec<String>> {
    program_calls(command, &["cargo"])
        .into_iter()
        .map(|(_, arguments)| arguments)
        .filter(|arguments| first_positional(arguments) == Some("clippy"))
}
pub fn cargo_shortfall(project: &Project) -> Vec<Finding> {
    let Some(manifest) = project.root_manifest(Ecosystem::Rust) else {
        return Vec::new();
    };
    let Some(gate) = fast_gate(project) else {
        return Vec::new();
    };
    let clippy: Vec<Vec<String>> = gate
        .commands
        .iter()
        .flat_map(|command| clippy_arguments(command))
        .collect();
    let warnings_denied =
        lints_deny_warnings(manifest) || clippy.iter().any(|arguments| clippy_denies_warnings(arguments));
    if clippy.is_empty() || warnings_denied {
        return Vec::new();
    }
    vec![Finding::code(
        project.shown(&gate.rule.path),
        gate.rule.line,
        CHECK_ID,
        Severity::Error,
        "cargo clippy does not deny warnings; use 'cargo clippy -- -D warnings' or deny warnings in [lints.rust] / [lints.clippy]",
    )]
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::repository::loading::load_project;
    use crate::project::repository::manifests::read_cargo_toml;
    use crate::project::tests_support::{TempProject, args};

    #[test]
    fn cargo_fmt_requires_check_mode() {
        assert!(fmt_check(&args(&["fmt", "--check"])));
        assert!(fmt_check(&args(&["fmt", "--", "--check"])));
        assert!(!fmt_check(&args(&["fmt"])));
        assert!(!fmt_check(&args(&["clippy", "--check"])));
    }
    #[test]
    fn cargo_clippy_recognises_denied_warnings() {
        assert!(clippy_denies_warnings(&args(&["clippy", "--", "-D", "warnings"])));
        assert!(clippy_denies_warnings(&args(&["clippy", "--", "-Dwarnings"])));
        assert!(clippy_denies_warnings(&args(&[
            "clippy", "--locked", "--", "--deny", "warnings"
        ])));
        assert!(!clippy_denies_warnings(&args(&["clippy", "--", "-D", "warn"])));
        assert!(!clippy_denies_warnings(&args(&["clippy", "-D", "warnings"])));
        assert!(!clippy_denies_warnings(&args(&["fmt", "--", "-Dwarnings"])));
    }
    #[test]
    fn clippy_gate_must_deny_warnings() {
        let project = TempProject::with_files(&[
            ("Cargo.toml", "[package]\nname = \"app\"\n"),
            ("Makefile", "check:\n\tcargo clippy\n"),
        ]);
        let loaded = load_project(&project.path());
        let findings = cargo_shortfall(&loaded);
        assert_eq!(findings.len(), 1);
        assert!(findings[0].message.contains("cargo clippy does not deny warnings"));
        for (manifest, recipe) in [
            ("[package]\nname = \"app\"\n", "cargo clippy -- -D warnings"),
            ("[package]\nname = \"app\"\n", "cargo clippy -- -Dwarnings"),
            (
                "[package]\nname = \"app\"\n[lints.rust]\nwarnings = \"deny\"\n",
                "cargo clippy",
            ),
            ("[workspace.lints.clippy]\nall = \"deny\"\n", "cargo clippy"),
        ] {
            let project = TempProject::new();
            project.write("Cargo.toml", manifest);
            project.write("Makefile", &format!("check:\n\t{recipe}\n"));
            let loaded = load_project(&project.path());
            assert!(cargo_shortfall(&loaded).is_empty(), "{recipe}");
        }
    }
    #[test]
    fn cargo_lint_tables_include_workspace_configuration() {
        for text in [
            "[lints.rust]\nunsafe_code = \"forbid\"\n",
            "[lints.clippy]\nall = \"deny\"\n",
            "[workspace.lints.rust]\nunsafe_code = \"forbid\"\n",
            "[workspace.lints.clippy]\nall = \"deny\"\n",
        ] {
            let manifest = read_cargo_toml("Cargo.toml", text).expect("valid manifest");
            assert!(has_lint_configuration(&manifest), "{text}");
        }
        let manifest = read_cargo_toml("Cargo.toml", "[package]\nname = \"app\"\n").expect("valid manifest");
        assert!(!has_lint_configuration(&manifest));
    }
}
