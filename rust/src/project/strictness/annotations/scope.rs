//! Argument and source-scope analysis for annotation enforcement probes.

use std::collections::BTreeMap;

use rustc_hash::FxHashSet;
use serde_json::Value;

use crate::project::repository::loading::Project;
use crate::project::repository::paths::{full_match, normpath};
use crate::project::strictness::strictness::UnverifiedConfigError;

const PYTHON_SUFFIXES: &[&str] = &[".py", ".pyi"];
pub const UNIVERSAL_PATTERNS: &[&str] = &["*", "**", "**/*.py", "*.py"];
const SOURCE_OVERRIDES: &[&str] = &[
    "-c",
    "--command",
    "-m",
    "--module",
    "-p",
    "--package",
    "--stdin-filename",
];
const VALUE_OPTIONS: &[&str] = &[
    "--select",
    "--extend-select",
    "--ignore",
    "--extend-ignore",
    "--output-format",
    "--output-file",
    "-o",
    "--target-version",
    "--cache-dir",
    "--color",
    "--fixable",
    "--unfixable",
    "--extend-fixable",
    "--disable-error-code",
    "--enable-error-code",
    "--python-version",
    "--platform",
    "--python-executable",
    "--follow-imports",
    "--junit-xml",
    "--html-report",
    "--txt-report",
    "--linecount-report",
];
const SAFE_FLAGS: &[&str] = &[
    "--strict",
    "--isolated",
    "--no-cache",
    "-n",
    "--quiet",
    "-q",
    "--verbose",
    "-v",
    "--silent",
    "-s",
    "--preview",
    "--no-preview",
    "--no-fix",
    "--ignore-noqa",
    "--no-respect-gitignore",
    "--respect-gitignore",
    "--force-exclude",
    "--no-force-exclude",
    "--no-incremental",
    "--show-error-codes",
    "--pretty",
    "--no-pretty",
    "--show-column-numbers",
    "--show-error-context",
    "--show-traceback",
    "--disallow-untyped-defs",
    "--allow-untyped-defs",
    "--warn-unused-ignores",
    "--non-interactive",
];

/// Statically readable values of an option, failing on dynamic forms.
pub fn option_values(arguments: &[String], name: &str) -> Result<Vec<String>, UnverifiedConfigError> {
    let mut values = Vec::new();
    let prefix = format!("{name}=");
    for (index, argument) in arguments.iter().enumerate() {
        if let Some(value) = argument.strip_prefix(&prefix) {
            values.push(value.to_string());
            continue;
        }
        if argument != name {
            continue;
        }
        match arguments.get(index + 1) {
            Some(following) if !following.starts_with("--") => values.push(following.clone()),
            _ => {
                return Err(UnverifiedConfigError::new(
                    "Makefile",
                    format!("{name} has no statically readable value"),
                ));
            }
        }
    }
    Ok(values)
}

/// Codes from a comma string or a string list.
pub fn codes(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::String(value)) => value.split(',').map(|code| code.trim().to_string()).collect(),
        Some(Value::Array(values)) => values.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        _ => Vec::new(),
    }
}

/// Codes from a slice of strings.
pub fn codes_of(values: &[String]) -> Vec<String> {
    values.iter().map(|value| value.trim().to_string()).collect()
}

/// True when any argument's option name is in `names`.
pub fn has_option(arguments: &[String], names: &[&str]) -> bool {
    arguments.iter().any(|argument| {
        let name = argument.split('=').next().unwrap_or(argument);
        names.contains(&name)
    })
}

/// Code lists supplied on the command line for one of the named options.
pub fn code_overrides(
    arguments: &[String],
    names: &[&str],
) -> Result<BTreeMap<String, Vec<String>>, UnverifiedConfigError> {
    let mut overrides = BTreeMap::new();
    for name in names {
        let values = option_values(arguments, &format!("--{name}"))?;
        if values.is_empty() {
            continue;
        }
        overrides.insert(
            (*name).to_string(),
            values
                .join(",")
                .split(',')
                .map(|code| code.trim().to_string())
                .collect(),
        );
    }
    Ok(overrides)
}

/// Positional targets of an annotation command.
pub fn target_paths(arguments: &[String]) -> Result<Vec<String>, UnverifiedConfigError> {
    let mut targets = Vec::new();
    let mut skip_value = false;
    for argument in arguments {
        if skip_value {
            skip_value = false;
            continue;
        }
        if !argument.starts_with('-') {
            targets.push(argument.clone());
            continue;
        }
        let (option, separator, _) = split_equals(argument);
        if !VALUE_OPTIONS.contains(&option) && !SAFE_FLAGS.contains(&option) {
            return Err(UnverifiedConfigError::new(
                "Makefile",
                format!("annotation source scope for {option} needs review"),
            ));
        }
        skip_value = VALUE_OPTIONS.contains(&option) && separator.is_empty();
    }
    if skip_value {
        return Err(UnverifiedConfigError::new(
            "Makefile",
            "annotation command ends with an option missing its value",
        ));
    }
    Ok(targets)
}

fn split_equals(argument: &str) -> (&str, &str, &str) {
    match argument.split_once('=') {
        Some((name, value)) => (name, "=", value),
        None => (argument, "", ""),
    }
}

/// Normalise a command target to a repository-relative path.
pub fn normalize_target(target: &str, absolute_root: &str) -> String {
    if target == absolute_root {
        return ".".to_string();
    }
    let prefix = format!("{absolute_root}/");
    let stripped = target.strip_prefix(&prefix).unwrap_or(target);
    normpath(stripped)
}

fn expand_gitignore_pattern(pattern: &str) -> Vec<String> {
    let without_trailing = pattern.trim_end_matches('/');
    let cleaned = without_trailing.trim_start_matches('/');
    if cleaned.is_empty() {
        return Vec::new();
    }
    if without_trailing.contains('/') {
        vec![cleaned.to_string()]
    } else {
        vec![cleaned.to_string(), format!("**/{cleaned}")]
    }
}

/// True when a gitignore-style pattern set excludes one of the sources.
pub fn excluded_python_sources(sources: &[String], patterns: &[String]) -> bool {
    let globs: Vec<String> = patterns
        .iter()
        .flat_map(|pattern| expand_gitignore_pattern(pattern))
        .flat_map(|base| [base.clone(), format!("{base}/**")])
        .collect();
    if globs.is_empty() {
        return false;
    }
    sources
        .iter()
        .any(|source| globs.iter().any(|glob| full_match(source, glob)))
}

/// Cheap gitignore pattern reader used by gate verification.
pub fn gitignore_patterns(text: &str) -> Vec<String> {
    let mut patterns = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
            continue;
        }
        let without_trailing = line.trim_end_matches('/');
        let cleaned = without_trailing.trim_start_matches('/');
        if cleaned.is_empty() {
            continue;
        }
        if without_trailing.contains('/') {
            patterns.push(format!("/{cleaned}"));
        } else {
            patterns.push(cleaned.to_string());
        }
    }
    patterns
}

/// Ensure an annotation invocation checks repository Python source, not a subset.
pub fn verify_source_scope(project: &Project, arguments: &[String], ruff: bool) -> Result<(), UnverifiedConfigError> {
    if arguments.iter().any(|argument| argument == "-") || has_option(arguments, SOURCE_OVERRIDES) {
        return Err(UnverifiedConfigError::new(
            "Makefile",
            "annotation command checks stdin, inline code, or a module rather than repository paths",
        ));
    }
    let sources: Vec<String> = project
        .files
        .iter()
        .filter(|path| PYTHON_SUFFIXES.iter().any(|suffix| path.ends_with(suffix)))
        .cloned()
        .collect();
    if sources.is_empty() {
        return Ok(());
    }
    let scoped = if ruff {
        arguments.get(1..).unwrap_or(&[])
    } else {
        arguments
    };
    let targets = target_paths(scoped)?;
    if ruff && targets.is_empty() {
        return Ok(());
    }
    let absolute_root = project.root.to_string_lossy().replace('\\', "/");
    let normalized: Vec<String> = targets
        .iter()
        .map(|target| normalize_target(target, &absolute_root))
        .collect();
    if normalized.iter().any(|target| target == ".") {
        return Ok(());
    }
    let exact: FxHashSet<&str> = normalized.iter().map(String::as_str).collect();
    let prefixes: Vec<String> = normalized
        .iter()
        .map(|target| format!("{}/", target.trim_end_matches('/')))
        .collect();
    let missing: Vec<&String> = sources
        .iter()
        .filter(|source| !exact.contains(source.as_str()))
        .filter(|source| !prefixes.iter().any(|prefix| source.starts_with(prefix)))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let joined = missing.iter().map(|path| path.as_str()).collect::<Vec<_>>().join(", ");
    Err(UnverifiedConfigError::new(
        "Makefile",
        format!("annotation command does not cover discovered Python source: {joined}"),
    ))
}
