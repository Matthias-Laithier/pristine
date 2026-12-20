use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;
use serde_json::{Map, Value};

use super::{Manifest, array, nested_table, parse_toml, table};

static REQUIREMENT_NAME: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\s*([A-Za-z0-9][A-Za-z0-9._-]*)").ok());
const JAVASCRIPT_RUNTIMES: &[&str] = &["node", "bun"];
const PACKAGE_DEPENDENCY_TABLES: &str = "dependencies devDependencies optionalDependencies peerDependencies";
const CARGO_DEPENDENCY_TABLES: &[&str] = &["dependencies", "dev-dependencies", "build-dependencies"];
pub fn python_name(name: &str) -> String {
    let mut normalized = String::with_capacity(name.len());
    for character in name.chars() {
        let separator = matches!(character, '-' | '_' | '.');
        if separator && normalized.ends_with('-') {
            continue;
        }
        normalized.push(if separator { '-' } else { character });
    }
    normalized.to_lowercase()
}
pub fn read_pyproject(path: &str, text: &str) -> Result<Manifest, String> {
    let document = parse_toml(text)?;
    let tool = table(&document, "tool");
    let poetry = table(&tool, "poetry");
    let pins_runtime = table(&document, "project").contains_key("requires-python")
        || table(&poetry, "dependencies").contains_key("python");
    Ok(Manifest {
        path: path.to_string(),
        dependencies: pyproject_dependencies(&document),
        settings: tool,
        scripts: BTreeMap::new(),
        pins_runtime,
    })
}
fn pyproject_dependencies(document: &Map<String, Value>) -> FxHashSet<String> {
    let mut names: FxHashSet<String> = requirement_lists(document)
        .iter()
        .flat_map(|requirements| requirement_names(requirements.iter()))
        .collect();
    names.extend(
        poetry_dependency_tables(&table(document, "tool"))
            .iter()
            .flat_map(|dependencies| dependencies.keys().map(|name| python_name(name))),
    );
    names
}
fn requirement_lists(document: &Map<String, Value>) -> Vec<Vec<Value>> {
    let project = table(document, "project");
    let tool = table(document, "tool");
    let mut lists = vec![
        array(&project, "dependencies"),
        array(&nested_table(&tool, "uv"), "dev-dependencies"),
    ];
    lists.extend(array_groups(&project, "optional-dependencies"));
    lists.extend(array_groups(document, "dependency-groups"));
    lists
}
fn array_groups(document: &Map<String, Value>, key: &str) -> Vec<Vec<Value>> {
    table(document, key)
        .values()
        .filter(|value| value.is_array())
        .map(|value| value.as_array().cloned().unwrap_or_default())
        .collect()
}
fn poetry_dependency_tables(tool: &Map<String, Value>) -> Vec<Map<String, Value>> {
    let poetry = table(tool, "poetry");
    let mut tables = vec![table(&poetry, "dependencies"), table(&poetry, "dev-dependencies")];
    tables.extend(
        table(&poetry, "group")
            .values()
            .filter_map(Value::as_object)
            .map(|group| table(group, "dependencies")),
    );
    tables
}
fn requirement_names<'a>(requirements: impl Iterator<Item = &'a Value>) -> Vec<String> {
    let Some(pattern) = LazyLock::force(&REQUIREMENT_NAME).as_ref() else {
        return Vec::new();
    };
    requirements
        .filter_map(Value::as_str)
        .filter_map(|requirement| pattern.captures(requirement))
        .map(|found| python_name(&found[1]))
        .collect()
}
pub fn read_package_json(path: &str, text: &str) -> Result<Manifest, String> {
    let document: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
    let Value::Object(document) = document else {
        return Err("the top level is not a JSON object".to_string());
    };
    let dependencies = PACKAGE_DEPENDENCY_TABLES
        .split_whitespace()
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
pub fn read_cargo_toml(path: &str, text: &str) -> Result<Manifest, String> {
    let document = parse_toml(text)?;
    let package = table(&document, "package");
    let workspace = table(&document, "workspace");
    let pins_runtime =
        package.contains_key("rust-version") || table(&workspace, "package").contains_key("rust-version");
    let mut settings = document.clone();
    let lints = cargo_lints(&document);
    if !lints.is_empty() {
        settings.insert("lints".to_string(), Value::Object(lints));
    }
    Ok(Manifest {
        path: path.to_string(),
        dependencies: cargo_dependencies(&document),
        settings,
        scripts: BTreeMap::new(),
        pins_runtime,
    })
}
pub fn cargo_lints(document: &Map<String, Value>) -> Map<String, Value> {
    let mut lints = table(&table(document, "workspace"), "lints");
    merge_lint_tables(&mut lints, table(document, "lints"));
    lints
}
fn cargo_dependencies(document: &Map<String, Value>) -> FxHashSet<String> {
    let mut tables: Vec<Map<String, Value>> = CARGO_DEPENDENCY_TABLES.iter().map(|key| table(document, key)).collect();
    let workspace = table(document, "workspace");
    tables.extend(CARGO_DEPENDENCY_TABLES.iter().map(|key| table(&workspace, key)));
    for target in table(document, "target").values().filter_map(Value::as_object) {
        tables.extend(CARGO_DEPENDENCY_TABLES.iter().map(|key| table(target, key)));
    }
    tables
        .iter()
        .flat_map(|dependencies| dependencies.keys().cloned())
        .collect()
}
fn merge_lint_tables(base: &mut Map<String, Value>, overlay: Map<String, Value>) {
    for (key, value) in overlay {
        let merged = match (base.remove(&key), value) {
            (Some(Value::Object(mut nested)), Value::Object(extra)) => {
                merge_lint_tables(&mut nested, extra);
                Value::Object(nested)
            }
            (_, value) => value,
        };
        base.insert(key, merged);
    }
}
