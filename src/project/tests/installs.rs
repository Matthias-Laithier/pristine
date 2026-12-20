use super::*;
use crate::project::tests_support::{TempProject, severity_messages as install_messages};

const CONTRACT: &str = "dev:\n\t./run\ncheck:\n\t./test\ncheck-all: check\n";
fn project(recipe: &str, extra: Option<(&str, &str)>, cargo: bool) -> TempProject {
    let project = TempProject::new();
    if cargo {
        project.write("Cargo.toml", "[package]\nname = \"app\"\n");
    }
    project.write("Makefile", &format!("{CONTRACT}install:\n\t{recipe}\n"));
    if let Some((path, content)) = extra {
        project.write(path, content);
    }
    project
}
fn assert_install(project: &TempProject, unfrozen: &str, frozen: &str) {
    assert_eq!(
        install_messages(project, unfrozen_installs),
        vec![(
            Severity::Error,
            format!("'{unfrozen}' can rewrite the lockfile; install in frozen mode with '{frozen}'")
        )]
    );
}
fn assert_clean(project: &TempProject, recipe: &str) {
    assert!(install_messages(project, unfrozen_installs).is_empty(), "{recipe}");
}
#[test]
fn unfrozen_installs_are_errors() {
    for (recipe, extra, unfrozen, frozen) in [
        ("uv sync --project app", None, "uv sync", "uv sync --locked"),
        (
            "cd web && npm install",
            Some(("web/package-lock.json", "{}")),
            "npm install",
            "npm ci",
        ),
        ("pnpm i --prod", None, "pnpm install", "pnpm install --frozen-lockfile"),
        ("yarn", None, "yarn install", "yarn install --immutable"),
    ] {
        assert_install(&project(recipe, extra, false), unfrozen, frozen);
    }
}
#[test]
fn frozen_install_forms_pass() {
    for (recipe, extra) in [
        ("uv sync --locked", None),
        ("uv sync --frozen --all-extras", None),
        ("npm install", None),
        ("npm ci", Some(("package-lock.json", "{}"))),
        ("npm install -g corepack", Some(("package-lock.json", "{}"))),
        ("pnpm install --frozen-lockfile", None),
        ("yarn install --immutable", None),
        ("yarn add left-pad", None),
        ("yarn --version", None),
    ] {
        assert_clean(&project(recipe, extra, false), recipe);
    }
}
#[test]
fn cargo_commands_require_a_frozen_lockfile() {
    for (recipe, unfrozen, frozen) in [
        ("cargo build", "cargo build", "cargo build --locked"),
        ("cargo test", "cargo test", "cargo test --locked"),
        ("cargo check", "cargo check", "cargo check --locked"),
        ("cargo clippy -- -D warnings", "cargo clippy", "cargo clippy --locked"),
    ] {
        assert_install(&project(recipe, None, true), unfrozen, frozen);
    }
}
#[test]
fn frozen_cargo_commands_and_non_cargo_recipes_pass() {
    for recipe in [
        "cargo build --locked",
        "cargo test --frozen",
        "cargo check --locked",
        "cargo clippy --frozen -- -D warnings",
        "cargo clippy --locked -- -Dwarnings",
    ] {
        assert_clean(&project(recipe, None, true), recipe);
    }
    assert_clean(&project("cargo test", None, false), "cargo test");
}
#[test]
fn frozen_environment_variable_is_honoured() {
    let project = TempProject::with_makefile(&format!("export UV_FROZEN := 1\n{CONTRACT}install:\n\tuv sync\n"));
    assert_clean(&project, "uv sync");
}
#[test]
fn package_scripts_are_honoured() {
    let project = TempProject::new();
    project.write(
        "package.json",
        "{\"engines\":{\"node\":\"22\"},\"scripts\":{\"setup\":\"pnpm install && pnpm build\"}}",
    );
    project.write("Makefile", &format!("{CONTRACT}install:\n\tpnpm run setup\n"));
    assert_install(&project, "pnpm install", "pnpm install --frozen-lockfile");
}
