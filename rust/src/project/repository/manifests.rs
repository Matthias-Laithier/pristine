//! Manifest readers for `pyproject.toml` and `package.json`.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;
use serde_json::{Map, Value};

use crate::project::repository::tools::Ecosystem;

static REQUIREMENT_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*([A-Za-z0-9][A-Za-z0-9._-]*)").expect("valid regex"));
static PYTHON_NAME_SEPARATORS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[-_.]+").expect("valid regex"));

const JAVASCRIPT_RUNTIMES: &[&str] = &["node", "bun"];
const PACKAGE_DEPENDENCY_TABLES: &[&str] = &[
    "dependencies",
    "devDependencies",
    "optionalDependencies",
    "peerDependencies",
];

/// Parsed dependency and configuration surface of a project manifest.
#[derive(Debug, Clone)]
pub struct Manifest {
    pub path: String,
    pub dependencies: FxHashSet<String>,
    pub settings: Map<String, Value>,
    pub scripts: BTreeMap<String, String>,
    pub pins_runtime: bool,
}

impl Manifest {
    /// True when the manifest declares a package or a settings table of the tool.
    pub fn declares(&self, tool: &crate::project::repository::tools::Tool) -> bool {
        tool.packages.iter().any(|package| self.dependencies.contains(*package))
            || tool.settings_keys.iter().any(|key| self.settings.contains_key(*key))
    }
}

/// Object at `key`, or an empty object.
pub fn table(document: &Map<String, Value>, key: &str) -> Map<String, Value> {
    match document.get(key) {
        Some(Value::Object(value)) => value.clone(),
        _ => Map::new(),
    }
}

/// Table nested under `parent[key]`, or an empty table.
pub fn nested_table(parent: &Map<String, Value>, key: &str) -> Map<String, Value> {
    table(parent, key)
}

/// Array at `key`, or an empty vector.
pub fn array(document: &Map<String, Value>, key: &str) -> Vec<Value> {
    match document.get(key) {
        Some(Value::Array(value)) => value.clone(),
        _ => Vec::new(),
    }
}

/// Strings of an array or a lone string value, ignoring other kinds.
pub fn string_list(document: &Map<String, Value>, key: &str) -> Vec<String> {
    match document.get(key) {
        Some(Value::String(value)) => vec![value.clone()],
        Some(Value::Array(values)) => values
            .iter()
            .filter_map(|value| value.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

/// Python truthiness over JSON values.
pub fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(Value::Number(value)) => value.as_f64().is_some_and(|number| number != 0.0),
        Some(Value::String(value)) => !value.is_empty(),
        Some(Value::Array(value)) => !value.is_empty(),
        Some(Value::Object(value)) => !value.is_empty(),
    }
}

/// Convert a TOML document into the shared JSON value model.
pub fn toml_to_json(value: toml::Value) -> Value {
    match value {
        toml::Value::String(value) => Value::String(value),
        toml::Value::Integer(value) => Value::from(value),
        toml::Value::Float(value) => serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number),
        toml::Value::Boolean(value) => Value::Bool(value),
        toml::Value::Datetime(value) => Value::String(value.to_string()),
        toml::Value::Array(values) => Value::Array(values.into_iter().map(toml_to_json).collect()),
        toml::Value::Table(values) => Value::Object(
            values
                .into_iter()
                .map(|(key, value)| (key, toml_to_json(value)))
                .collect(),
        ),
    }
}

/// Parse a TOML document into an object, or fail with a readable reason.
pub fn parse_toml(text: &str) -> Result<Map<String, Value>, String> {
    let value: toml::Value =
        toml::from_str(text).map_err(|error| error.to_string().lines().next().unwrap_or_default().to_string())?;
    match toml_to_json(value) {
        Value::Object(document) => Ok(document),
        _ => Err("the top level is not a TOML table".to_string()),
    }
}

/// Normalise a Python requirement name the way packaging does.
pub fn python_name(name: &str) -> String {
    PYTHON_NAME_SEPARATORS.replace_all(name, "-").to_lowercase()
}

fn requirement_names<'a>(requirements: impl Iterator<Item = &'a Value>) -> Vec<String> {
    requirements
        .filter_map(Value::as_str)
        .filter_map(|requirement| REQUIREMENT_NAME.captures(requirement))
        .map(|captures| python_name(&captures[1]))
        .collect()
}

fn pyproject_dependencies(document: &Map<String, Value>) -> FxHashSet<String> {
    let project = table(document, "project");
    let tool = table(document, "tool");
    let poetry = table(&tool, "poetry");
    let mut requirement_lists: Vec<Vec<Value>> = vec![
        array(&project, "dependencies"),
        array(&nested_table(&tool, "uv"), "dev-dependencies"),
    ];
    requirement_lists.extend(
        table(&project, "optional-dependencies")
            .values()
            .filter(|value| value.is_array())
            .map(|value| value.as_array().cloned().unwrap_or_default()),
    );
    requirement_lists.extend(
        table(document, "dependency-groups")
            .values()
            .filter(|value| value.is_array())
            .map(|value| value.as_array().cloned().unwrap_or_default()),
    );
    let mut poetry_tables: Vec<Map<String, Value>> =
        vec![table(&poetry, "dependencies"), table(&poetry, "dev-dependencies")];
    poetry_tables.extend(
        table(&poetry, "group")
            .values()
            .filter_map(Value::as_object)
            .map(|group| table(group, "dependencies")),
    );
    let mut names: FxHashSet<String> = requirement_lists
        .iter()
        .flat_map(|requirements| requirement_names(requirements.iter()))
        .collect();
    names.extend(
        poetry_tables
            .iter()
            .flat_map(|dependencies| dependencies.keys().map(|name| python_name(name))),
    );
    names
}

/// Read `pyproject.toml` dependencies, `[tool]` settings and runtime pins.
pub fn read_pyproject(path: &str, text: &str) -> Result<Manifest, String> {
    let document = parse_toml(text)?;
    let tool = table(&document, "tool");
    let pins_runtime = table(&document, "project").contains_key("requires-python")
        || table(&nested_table(&tool, "poetry"), "dependencies").contains_key("python");
    Ok(Manifest {
        path: path.to_string(),
        dependencies: pyproject_dependencies(&document),
        settings: tool,
        scripts: BTreeMap::new(),
        pins_runtime,
    })
}

/// Read `package.json` dependencies, scripts and runtime pins.
pub fn read_package_json(path: &str, text: &str) -> Result<Manifest, String> {
    let document: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
    let Value::Object(document) = document else {
        return Err("the top level is not a JSON object".to_string());
    };
    let dependencies = PACKAGE_DEPENDENCY_TABLES
        .iter()
        .flat_map(|key| table(&document, key).into_iter().map(|(name, _)| name))
        .collect();
    let scripts = table(&document, "scripts")
        .into_iter()
        .filter_map(|(name, body)| body.as_str().map(|body| (name, body.to_string())))
        .collect();
    let package_manager = document.get("packageManager").and_then(Value::as_str);
    let pins_runtime = package_manager.is_some_and(|manager| manager.starts_with("bun@"))
        || JAVASCRIPT_RUNTIMES
            .iter()
            .any(|runtime| table(&document, "engines").contains_key(*runtime));
    Ok(Manifest {
        path: path.to_string(),
        dependencies,
        settings: document,
        scripts,
        pins_runtime,
    })
}

/// Parses one manifest document of an ecosystem.
pub type ManifestParser = fn(&str, &str) -> Result<Manifest, String>;

/// Root manifest filename and reader for each ecosystem.
pub fn reader(ecosystem: Ecosystem) -> (&'static str, ManifestParser) {
    match ecosystem {
        Ecosystem::Python => ("pyproject.toml", read_pyproject),
        Ecosystem::JavaScript => ("package.json", read_package_json),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pyproject_dependencies_cover_modern_tables() {
        let text = r#"
[project]
name = "app"
requires-python = ">=3.13"
dependencies = ["Ruff>=0.6", "MyPy[reports]==1.0"]
[project.optional-dependencies]
docs = ["mkdocs"]
[dependency-groups]
dev = ["pytest", "basedpyright"]
[tool.poetry.dependencies]
python = "^3.12"
Django = "^5"
[tool.poetry.group.dev.dependencies]
black = "^24"
"#;
        let manifest = read_pyproject("pyproject.toml", text).expect("valid manifest");
        for expected in [
            "ruff",
            "mypy",
            "mkdocs",
            "pytest",
            "basedpyright",
            "python",
            "django",
            "black",
        ] {
            assert!(manifest.dependencies.contains(expected), "missing {expected}");
        }
        assert!(manifest.pins_runtime);
        assert!(manifest.settings.contains_key("poetry"));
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
}
