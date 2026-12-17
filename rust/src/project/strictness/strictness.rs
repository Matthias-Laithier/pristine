//! Shared strictness probe types and configuration helpers.

use std::fmt;

use serde_json::{Map, Value};

use crate::project::repository::loading::Project;
use crate::project::repository::manifests::string_list as manifest_string_list;
use crate::project::repository::paths::{dirname, join, normpath};
use crate::project::strictness::jsonc::parse_jsonc;
use crate::reports::findings::{Finding, Severity};

pub const CHECK_ID: &str = "PROJ-3";

/// Tool arguments of every type-checker invocation in the gate.
pub type Arguments = Vec<Vec<String>>;

/// A concrete strictness gap in a configuration or gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortfall {
    pub path: String,
    pub fix: String,
}

impl Shortfall {
    pub fn new(path: impl Into<String>, fix: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            fix: fix.into(),
        }
    }
}

/// Configuration that cannot be statically verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnverifiedConfigError {
    pub path: String,
    pub reason: String,
}

impl UnverifiedConfigError {
    pub fn new(path: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            reason: reason.into(),
        }
    }
}

impl fmt::Display for UnverifiedConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.path, self.reason)
    }
}

pub type StrictnessResult = Result<Option<Shortfall>, UnverifiedConfigError>;

/// A named strict-mode probe for a type checker.
#[derive(Debug, Clone, Copy)]
pub struct Probe {
    pub subject: &'static str,
    pub check: fn(&Project, &Arguments) -> StrictnessResult,
}

/// True when any invocation passes `--strict`.
pub fn passes_strict_flag(calls: &Arguments) -> bool {
    calls
        .iter()
        .any(|arguments| arguments.iter().any(|argument| argument == "--strict"))
}

/// Read and cache a JSON/JSONC configuration object.
pub fn read_json_config(project: &Project, path: &str) -> Result<Map<String, Value>, UnverifiedConfigError> {
    if let Some(cached) = project.json_cache.borrow().get(path) {
        return Ok(cached.clone());
    }
    let Some(text) = project.reader.text(path) else {
        return Err(UnverifiedConfigError::new(path, format!("{path} is unreadable")));
    };
    let document = parse_jsonc(&text).map_err(|error| {
        UnverifiedConfigError::new(path, format!("{path} is not valid JSON with comments ({error})"))
    })?;
    let Value::Object(document) = document else {
        return Err(UnverifiedConfigError::new(
            path,
            format!("the top level of {path} is not a JSON object"),
        ));
    };
    project
        .json_cache
        .borrow_mut()
        .insert(path.to_string(), document.clone());
    Ok(document)
}

/// String or string-list values of a configuration key.
pub fn string_list(document: &Map<String, Value>, key: &str) -> Vec<String> {
    manifest_string_list(document, key)
}

/// Resolve a configuration-relative reference to a repository file.
pub fn resolve_local_relative(
    project: &Project,
    origin: &str,
    reference: &str,
    suffixes: &[&str],
) -> Result<String, UnverifiedConfigError> {
    let target = normpath(&join(dirname(origin), reference));
    for suffix in suffixes {
        let candidate = normpath(&format!("{target}{suffix}"));
        if project.reader.is_local_file(&candidate) {
            return Ok(candidate);
        }
    }
    Err(UnverifiedConfigError::new(
        origin,
        format!("{origin} refers to {reference}, which is not a file of the repository"),
    ))
}

/// A warning finding that records an incomplete verification.
pub fn unverified_finding(project: &Project, path: &str, message: impl Into<String>) -> Finding {
    Finding::verification(project.shown(path), 1, CHECK_ID, Severity::Warning, message.into())
}
