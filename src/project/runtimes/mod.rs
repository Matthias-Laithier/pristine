use crate::project::repository::loading::Project;
use crate::project::repository::tools::Ecosystem;
use crate::reports::findings::{Finding, Severity};

pub const CHECK_ID: &str = "PROJ-4";
const NODE_FILES: &[&str] = &[".nvmrc", ".node-version"];
const RUST_FILES: &[&str] = &["rust-toolchain.toml", "rust-toolchain"];
const RUNTIME_PINS: &[Pin] = &[
    Pin(Ecosystem::Python, "Python", &[".python-version"], "requires-python"),
    Pin(Ecosystem::JavaScript, "Node.js", NODE_FILES, "engines.node"),
    Pin(Ecosystem::Rust, "Rust", RUST_FILES, "package.rust-version"),
];
struct Pin(Ecosystem, &'static str, &'static [&'static str], &'static str);
fn unpinned(project: &Project, pin: &Pin) -> Vec<Finding> {
    let Pin(ecosystem, runtime, version_files, manifest_field) = pin;
    let Some(manifest) = project.root_manifest(*ecosystem) else {
        return Vec::new();
    };
    if manifest.pins_runtime || version_files.iter().any(|name| project.entries.contains(*name)) {
        return Vec::new();
    }
    let mut locations = format!("set {manifest_field} in {}", manifest.path);
    if !version_files.is_empty() {
        locations = format!("{locations} or add one of {}", version_files.join(", "));
    }
    vec![Finding::code(
        project.shown(&manifest.path),
        1,
        CHECK_ID,
        Severity::Warning,
        format!("the {runtime} version is not pinned; {locations}"),
    )]
}
pub fn unpinned_runtimes(project: &Project) -> Vec<Finding> {
    RUNTIME_PINS.iter().flat_map(|pin| unpinned(project, pin)).collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests_support::{TempProject, messages};

    #[test]
    fn unpinned_runtimes_are_warnings() {
        let project = TempProject::with_files(&[("pyproject.toml", "[project]\nname = \"app\"\n")]);
        assert_eq!(
            messages(&project, unpinned_runtimes),
            vec![
                "the Python version is not pinned; set requires-python in pyproject.toml or add one of .python-version"
            ]
        );
        let project = TempProject::with_files(&[("package.json", "{}")]);
        assert_eq!(
            messages(&project, unpinned_runtimes),
            vec![
                "the Node.js version is not pinned; set engines.node in package.json or add one of .nvmrc, .node-version"
            ]
        );
    }
    #[test]
    fn rust_runtime_pins_are_recognised() {
        let project = TempProject::with_files(&[("Cargo.toml", "[package]\nname = \"app\"\n")]);
        assert_eq!(
            messages(&project, unpinned_runtimes),
            vec![
                "the Rust version is not pinned; set package.rust-version in Cargo.toml or add one of rust-toolchain.toml, rust-toolchain"
            ]
        );
        for (manifest, toolchain) in [
            ("[package]\nrust-version = \"1.85\"\n", None),
            ("[workspace.package]\nrust-version = \"1.85\"\n", None),
            (
                "[package]\nname = \"app\"\n",
                Some(("rust-toolchain.toml", "[toolchain]\nchannel = \"1.85.0\"\n")),
            ),
            ("[package]\nname = \"app\"\n", Some(("rust-toolchain", "1.85.0\n"))),
        ] {
            let project = TempProject::new();
            project.write("Cargo.toml", manifest);
            if let Some((path, content)) = toolchain {
                project.write(path, content);
            }
            assert!(messages(&project, unpinned_runtimes).is_empty());
        }
    }
    fn assert_runtime_pin_form(files: Vec<(&str, &str)>, name: &str) {
        let project = TempProject::with_files(&files);
        assert!(
            messages(&project, unpinned_runtimes).is_empty(),
            "unexpected findings for {name}"
        );
    }
    #[test]
    fn all_runtime_pin_forms_pass() {
        let mixed = TempProject::with_files(&[
            ("pyproject.toml", "[project]\nrequires-python = \">=3.13\"\n"),
            ("package.json", "{\"engines\":{\"node\":\"22\"}}"),
            ("Cargo.toml", "[package]\nrust-version = \"1.85\"\n"),
        ]);
        assert!(messages(&mixed, unpinned_runtimes).is_empty());
        for (files, name) in [
            (
                vec![("pyproject.toml", "[project]\nrequires-python = \">=3.13\"\n")],
                "requires-python",
            ),
            (
                vec![("pyproject.toml", "[tool.poetry.dependencies]\npython = \"^3.12\"\n")],
                "poetry",
            ),
            (
                vec![("pyproject.toml", "[project]\n"), (".python-version", "3.13\n")],
                "python-version",
            ),
            (vec![("package.json", "{\"engines\":{\"node\":\">=22\"}}")], "engines"),
            (vec![("package.json", "{\"packageManager\":\"bun@1.3.0\"}")], "bun"),
            (vec![("package.json", "{}"), (".nvmrc", "22\n")], "nvmrc"),
        ] {
            assert_runtime_pin_form(files, name);
        }
    }
}
