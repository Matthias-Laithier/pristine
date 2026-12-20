use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Map, Value};

use crate::project::repository::tools::{Ecosystem, Tool};

mod formats;

pub use formats::{cargo_lints, python_name, read_cargo_toml, read_package_json, read_pyproject};

#[derive(Debug)]
pub struct SourceReader {
    pub root: PathBuf,
    resolved_root: PathBuf,
    pub checked: RefCell<BTreeSet<String>>,
    pub unchecked: RefCell<BTreeMap<String, String>>,
    cache: RefCell<FxHashMap<String, Option<String>>>,
}
impl SourceReader {
    pub fn new(root: PathBuf) -> Self {
        let resolved_root = fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
        Self {
            root,
            resolved_root,
            checked: RefCell::new(BTreeSet::new()),
            unchecked: RefCell::new(BTreeMap::new()),
            cache: RefCell::new(FxHashMap::default()),
        }
    }
    pub fn text(&self, relative: &str) -> Option<String> {
        if let Some(cached) = self.cache.borrow().get(relative) {
            return cached.clone();
        }
        let content = fs::read_to_string(self.root.join(relative));
        if let Err(error) = &content {
            let reason = format!("unreadable: {error}");
            self.unchecked.borrow_mut().insert(relative.to_string(), reason);
        } else {
            self.checked.borrow_mut().insert(relative.to_string());
        }
        self.cache
            .borrow_mut()
            .insert(relative.to_string(), content.as_ref().ok().cloned());
        content.ok()
    }
    pub fn reject(&self, relative: &str, reason: String) {
        self.checked.borrow_mut().remove(relative);
        self.unchecked.borrow_mut().insert(relative.to_string(), reason);
    }
    pub fn is_local_file(&self, relative: &str) -> bool {
        let Ok(candidate) = fs::canonicalize(self.root.join(relative)) else {
            return false;
        };
        candidate.starts_with(&self.resolved_root) && candidate.is_file()
    }
}
#[derive(Debug, Clone)]
pub struct Manifest {
    pub path: String,
    pub dependencies: FxHashSet<String>,
    pub settings: Map<String, Value>,
    pub scripts: BTreeMap<String, String>,
    pub pins_runtime: bool,
}
impl Manifest {
    pub fn declares(&self, tool: &Tool) -> bool {
        tool.packages.iter().any(|package| self.dependencies.contains(*package))
            || tool.settings_keys.iter().any(|key| self.settings.contains_key(*key))
    }
}
pub type ManifestParser = fn(&str, &str) -> Result<Manifest, String>;
pub fn table(document: &Map<String, Value>, key: &str) -> Map<String, Value> {
    match document.get(key) {
        Some(Value::Object(value)) => value.clone(),
        _ => Map::new(),
    }
}

pub use table as nested_table;

pub fn array(document: &Map<String, Value>, key: &str) -> Vec<Value> {
    match document.get(key) {
        Some(Value::Array(value)) => value.clone(),
        _ => Vec::new(),
    }
}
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
pub fn parse_toml(text: &str) -> Result<Map<String, Value>, String> {
    let value: toml::Value = toml::from_str(text).map_err(|error| first_line(&error.to_string()))?;
    match toml_to_json(value) {
        Value::Object(document) => Ok(document),
        _ => Err("the top level is not a TOML table".to_string()),
    }
}
fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().to_string()
}
pub fn reader(ecosystem: Ecosystem) -> (&'static str, ManifestParser) {
    match ecosystem {
        Ecosystem::Python => ("pyproject.toml", read_pyproject),
        Ecosystem::JavaScript => ("package.json", read_package_json),
        Ecosystem::Rust => ("Cargo.toml", read_cargo_toml),
    }
}
