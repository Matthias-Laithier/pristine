use crate::project::repository::manifests::{
    cargo_lints, parse_toml, python_name, read_cargo_toml, read_package_json, read_pyproject, table,
};

#[test]
fn pyproject_dependencies_cover_modern_tables() {
    let text = r#"
[project]
name = "app"
requires-python = ">=3.13"
dependencies = ["Ruff>=0.6", "MyPy[reports]==1.0"]
optional-dependencies.docs = ["mkdocs"]
[dependency-groups]
dev = ["pytest", "basedpyright"]
"#;
    let manifest = read_pyproject("pyproject.toml", text).expect("valid manifest");
    let expected = ["ruff", "mypy", "mkdocs", "pytest", "basedpyright"];
    for name in expected {
        assert!(manifest.dependencies.contains(name), "missing {name}");
    }
    assert!(manifest.pins_runtime);
    assert!(!manifest.settings.contains_key("poetry"));
}
#[test]
fn pyproject_poetry_tables_are_read() {
    let text = r#"
[tool.poetry.dependencies]
python = "^3.12"
Django = "^5"
[tool.poetry.group.dev.dependencies]
black = "^24"
"#;
    let manifest = read_pyproject("pyproject.toml", text).expect("valid manifest");
    for name in ["python", "django", "black"] {
        assert!(manifest.dependencies.contains(name), "missing {name}");
    }
    assert!(manifest.pins_runtime);
    assert!(manifest.settings.contains_key("poetry"));
}
#[test]
fn cargo_manifest_reads_dependencies_runtime_and_lints() {
    let text = r#"
[package]
name = "app"
rust-version = "1.85"
[dependencies]
serde = "1"
[dev-dependencies]
tempfile = "3"
[build-dependencies]
cc = "1"
[target.'cfg(unix)'.dependencies]
libc = "0.2"
[lints.rust]
unsafe_code = "forbid"
[lints.clippy]
all = "deny"
"#;
    let manifest = read_cargo_toml("Cargo.toml", text).expect("valid manifest");
    assert!(manifest.pins_runtime);
    for expected in ["serde", "tempfile", "cc", "libc"] {
        assert!(manifest.dependencies.contains(expected), "missing {expected}");
    }
    let lints = table(&manifest.settings, "lints");
    assert!(lints.contains_key("rust"));
    assert!(lints.contains_key("clippy"));
}
#[test]
fn cargo_workspace_runtime_and_lints_are_visible() {
    let text = r#"
[workspace.package]
rust-version = "1.85"
[workspace.lints.rust]
unsafe_code = "forbid"
[workspace.lints.clippy]
all = "deny"
[lints.rust]
missing_docs = "deny"
"#;
    let manifest = read_cargo_toml("Cargo.toml", text).expect("valid manifest");
    assert!(manifest.pins_runtime);
    let lints = cargo_lints(&manifest.settings);
    assert!(lints.contains_key("clippy"));
    let rust = table(&lints, "rust");
    assert!(rust.contains_key("unsafe_code"));
    assert!(rust.contains_key("missing_docs"));
}
#[test]
fn package_scripts_and_runtime_pins() {
    let text = r#"{"engines":{"node":">=22"},"scripts":{"lint":"eslint .","bad":1},"dependencies":{"react":"19"}}"#;
    let manifest = read_package_json("package.json", text).expect("valid manifest");
    assert!(manifest.pins_runtime);
    assert!(manifest.dependencies.contains("react"));
    assert_eq!(manifest.scripts.get("lint").map(String::as_str), Some("eslint ."));
    assert!(!manifest.scripts.contains_key("bad"));
}
#[test]
fn package_json_must_be_an_object() {
    assert!(read_package_json("package.json", "[]").is_err());
    assert!(read_package_json("package.json", "{").is_err());
}
#[test]
fn toml_errors_report_the_first_line_only() {
    let reason = parse_toml("[project\nname = 1").expect_err("invalid toml");
    assert_eq!(reason.lines().count(), 1);
}
#[test]
fn python_names_are_canonicalised() {
    assert_eq!(python_name("Ruff"), "ruff");
    assert_eq!(python_name("my_py.Thing"), "my-py-thing");
    assert_eq!(python_name("a__b"), "a-b");
}
