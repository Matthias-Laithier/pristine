use crate::project::repository::paths::{
    basename, component_match, dirname, full_match, has_wildcard, join, normpath, relative_display,
};
use crate::project::repository::tools::{ArgsTest, Ecosystem, Role, TOOLS, first_positional, tool};
use crate::project::tests_support::{TempProject, args, loaded};

#[test]
fn loading_collects_entries_files_and_manifests() {
    let project = TempProject::with_files(&[
        ("Makefile", "dev:\n\t./run\n"),
        ("package.json", "{\"engines\":{\"node\":\"22\"}}"),
        ("web/package.json", "{\"engines\":{\"node\":\"22\"}}"),
        ("node_modules/x/package.json", "{}"),
        ("template/Makefile", "dev:\n"),
    ]);
    let loaded = loaded(&project);
    assert!(loaded.entries.contains("Makefile"));
    assert!(loaded.files.contains(&"web/package.json".to_string()));
    assert!(!loaded.files.iter().any(|path| path.starts_with("node_modules")));
    assert!(!loaded.files.iter().any(|path| path.starts_with("template")));
    assert_eq!(loaded.makefile_path.as_deref(), Some("Makefile"));
    assert_eq!(loaded.javascript_manifests.len(), 2);
    assert!(loaded.root_manifest(Ecosystem::JavaScript).is_some());
}
#[test]
fn invalid_manifest_is_unchecked() {
    let project = TempProject::with_files(&[("package.json", "{")]);
    let loaded = loaded(&project);
    assert!(loaded.javascript_manifests.is_empty());
    let unchecked = loaded.reader.unchecked.borrow();
    assert!(
        unchecked
            .get("package.json")
            .is_some_and(|reason| reason.starts_with("invalid package.json"))
    );
    assert!(!loaded.reader.checked.borrow().contains("package.json"));
}
#[test]
fn shown_paths_are_relative_to_the_working_directory() {
    let project = TempProject::with_files(&[("Dockerfile", "FROM scratch\n")]);
    let loaded = loaded(&project);
    let shown = loaded.shown("Dockerfile");
    assert!(shown.ends_with("Dockerfile"));
    assert!(!shown.starts_with("./"));
    assert!(loaded.file_names().contains("Dockerfile"));
    assert_eq!(loaded.files_named(&["Dockerfile"]), vec!["Dockerfile".to_string()]);
    assert_eq!(loaded.container_build_files(), vec!["Dockerfile".to_string()]);
}
#[test]
fn normpath_collapses_components() {
    for (path, expected) in [
        ("./config/../x", "x"),
        ("../outside.toml", "../outside.toml"),
        ("a//b/", "a/b"),
        (".", "."),
        ("/a/../../b", "/b"),
        ("//server", "//server"),
        ("a/../..", ".."),
        ("", "."),
    ] {
        assert_eq!(normpath(path), expected);
    }
}
#[test]
fn full_match_handles_double_star() {
    for (path, pattern, expected) in [
        ("src/domain/order.py", "src/domain/**", true),
        ("src/features/auth/login.py", "src/features/*", false),
        ("src/features/auth/login.py", "src/features/*/**", true),
        ("src/features/auth/login.py", "src/features/*/x", false),
        ("src", "src/**", false),
        ("src/missing/anything.py", "src/missing/**", true),
        ("a/b/c", "a/**/c", true),
        ("a/b/c", "a/*/c", true),
        ("file.py", "**/*.py", true),
        ("anything", "**", true),
    ] {
        assert_eq!(full_match(path, pattern), expected, "{path} {pattern}");
    }
}
#[test]
fn component_match_supports_wildcards() {
    for (name, pattern, expected) in [
        (".prettierrc", ".prettierrc*", true),
        ("eslint.config.mjs", "eslint.config.*", true),
        ("eslint.config.mjs", ".eslintrc*", false),
        ("style.tsx", "*.tsx", true),
        ("a.ts", "*.[tj]s", true),
        ("a.ts", "*.[!p]s", true),
        ("a.ps", "*.[!p]s", false),
        ("a.tsx", "*.ts", false),
    ] {
        assert_eq!(component_match(name, pattern), expected, "{name} {pattern}");
    }
}
#[test]
fn posix_path_pieces_match_their_python_counterparts() {
    assert_eq!(basename("web/package.json"), "package.json");
    assert_eq!(basename("Makefile"), "Makefile");
    assert_eq!(dirname("web/package.json"), "web");
    assert_eq!(dirname("Makefile"), "");
    assert_eq!(join("web", "app.ts"), "web/app.ts");
    assert_eq!(join("web/", "app.ts"), "web/app.ts");
    assert_eq!(join("web", "/abs.ts"), "/abs.ts");
    assert_eq!(join("", "app.ts"), "app.ts");
}
#[test]
fn relative_display_strips_the_current_directory() {
    assert_eq!(relative_display("/work/app/x.py", "/work/app"), "x.py");
    assert_eq!(relative_display("/work/app", "/work/app"), ".");
    assert_eq!(relative_display("/work/other/x.py", "/work/app"), "/work/other/x.py");
    assert!(has_wildcard("*.rs"));
    assert!(!has_wildcard("main.rs"));
}
#[test]
fn subcommands_skip_options() {
    let test = ArgsTest::Subcommand(&["check"]);
    assert!(test.test(&args(&["check", "."])));
    assert!(test.test(&args(&["--isolated", "check"])));
    assert!(!test.test(&args(&["--strict"])));
    assert!(!test.test(&[]));
}
#[test]
fn composed_tests_match_python_helpers() {
    let biome = tool("biome").expect("biome tool");
    assert!(biome.test(Role::Formatter, &args(&["check", "."])));
    assert!(biome.test(Role::Formatter, &args(&["format", "."])));
    assert!(!biome.test(Role::Formatter, &args(&["format", "--write", "."])));
    let ruff = tool("ruff").expect("ruff tool");
    assert!(ruff.test(Role::Formatter, &args(&["format", "--check", "."])));
    assert!(!ruff.test(Role::Formatter, &args(&["format", "."])));
}
#[test]
fn cargo_checks_require_fmt_check_and_recognise_clippy() {
    let cargo = tool("cargo").expect("cargo tool");
    assert!(cargo.test(Role::Formatter, &args(&["fmt", "--check"])));
    assert!(cargo.test(Role::Formatter, &args(&["fmt", "--", "--check"])));
    assert!(!cargo.test(Role::Formatter, &args(&["fmt"])));
    assert!(!cargo.test(Role::Formatter, &args(&["clippy", "--check"])));
    assert!(cargo.test(Role::Linter, &args(&["clippy", "--", "-D", "warnings"])));
    assert!(!cargo.test(Role::Linter, &args(&["fmt", "--check"])));
    assert!(!cargo.has_role(Role::TypeChecker));
}
#[test]
fn every_tool_entry_is_unique() {
    let names: Vec<&str> = TOOLS.iter().map(|entry| entry.name).collect();
    for (index, name) in names.iter().enumerate() {
        assert!(!names[..index].contains(name), "duplicate tool {name}");
    }
    assert_eq!(first_positional(&args(&["-x", "run"])), Some("run"));
    assert_eq!(first_positional(&args(&["-x"])), None);
    assert_eq!(Ecosystem::Rust.manifest_filename(), "Cargo.toml");
    assert_eq!(Role::TypeChecker.as_str(), "type checker");
}
