//! PROJ-4: runtime version declarations.

use crate::project::repository::loading::Project;
use crate::project::repository::tools::Ecosystem;
use crate::reports::findings::{Finding, Severity};

pub const CHECK_ID: &str = "PROJ-4";

struct RuntimePin {
    ecosystem: Ecosystem,
    runtime: &'static str,
    version_files: &'static [&'static str],
    manifest_field: &'static str,
}

const RUNTIME_PINS: &[RuntimePin] = &[
    RuntimePin {
        ecosystem: Ecosystem::Python,
        runtime: "Python",
        version_files: &[".python-version"],
        manifest_field: "requires-python",
    },
    RuntimePin {
        ecosystem: Ecosystem::JavaScript,
        runtime: "Node.js",
        version_files: &[".nvmrc", ".node-version"],
        manifest_field: "engines.node",
    },
];

fn unpinned(project: &Project, pin: &RuntimePin) -> Vec<Finding> {
    let Some(manifest) = project.root_manifest(pin.ecosystem) else {
        return Vec::new();
    };
    if manifest.pins_runtime || pin.version_files.iter().any(|name| project.entries.contains(*name)) {
        return Vec::new();
    }
    let mut locations = format!("set {} in {}", pin.manifest_field, manifest.path);
    if !pin.version_files.is_empty() {
        locations = format!("{locations} or add one of {}", pin.version_files.join(", "));
    }
    vec![Finding::code(
        project.shown(&manifest.path),
        1,
        CHECK_ID,
        Severity::Warning,
        format!("the {} version is not pinned; {locations}", pin.runtime),
    )]
}

fn unpinned_runtimes(project: &Project) -> Vec<Finding> {
    RUNTIME_PINS.iter().flat_map(|pin| unpinned(project, pin)).collect()
}

pub const CHECKS: &[fn(&Project) -> Vec<Finding>] = &[unpinned_runtimes];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::repository::loading::load_project;
    use crate::project::tests_support::TempProject;

    fn messages(project: &TempProject) -> Vec<String> {
        let loaded = load_project(&project.path());
        CHECKS
            .iter()
            .flat_map(|check| check(&loaded))
            .map(|finding| finding.message)
            .collect()
    }

    #[test]
    fn unpinned_runtimes_are_warnings() {
        let project = TempProject::new();
        project.write("pyproject.toml", "[project]\nname = \"app\"\n");
        assert_eq!(
            messages(&project),
            vec![
                "the Python version is not pinned; set requires-python in pyproject.toml or add one of .python-version"
            ]
        );
        let project = TempProject::new();
        project.write("package.json", "{}");
        assert_eq!(
            messages(&project),
            vec![
                "the Node.js version is not pinned; set engines.node in package.json or add one of .nvmrc, .node-version"
            ]
        );
    }

    #[test]
    fn pinned_runtimes_pass() {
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
            let project = TempProject::new();
            for (path, content) in files {
                project.write(path, content);
            }
            assert!(messages(&project).is_empty(), "unexpected findings for {name}");
        }
    }
}
