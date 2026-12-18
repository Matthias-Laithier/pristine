use rustc_hash::FxHashSet;

use crate::project::repository::loading::Project;
use crate::project::repository::paths::{contains_word, full_match};
use crate::project::strictness::linting::shared::UnverifiedConfigError as ConfigError;

mod targets;
pub use targets::{code_overrides, codes, codes_of, has_option, normalize_target, option_values, target_paths};

pub const UNIVERSAL_PATTERNS: &[&str] = &["*", "**", "**/*.py", "*.py"];
const SOURCE_OVERRIDES: &str = "-c --command -m --module -p --package --stdin-filename";
const VALUE_OPTIONS: &str = concat!(
    "--select --extend-select --ignore --extend-ignore --output-format --output-file -o ",
    "--target-version --cache-dir --color --fixable --unfixable --extend-fixable ",
    "--disable-error-code --enable-error-code --python-version --platform --python-executable ",
    "--follow-imports --junit-xml --html-report --txt-report --linecount-report"
);
const SAFE_FLAGS: &str = concat!(
    "--strict --isolated --no-cache -n --quiet -q --verbose -v --silent -s --preview ",
    "--no-preview --no-fix --ignore-noqa --no-respect-gitignore --respect-gitignore ",
    "--force-exclude --no-force-exclude --no-incremental --show-error-codes --pretty ",
    "--no-pretty --show-column-numbers --show-error-context --show-traceback ",
    "--disallow-untyped-defs --allow-untyped-defs --warn-unused-ignores --non-interactive"
);
fn expand_gitignore_pattern(pattern: &str) -> Vec<String> {
    let cleaned = pattern.trim_end_matches('/').trim_start_matches('/');
    if cleaned.is_empty() {
        return Vec::new();
    }
    if pattern.trim_end_matches('/').contains('/') {
        vec![cleaned.to_string()]
    } else {
        vec![cleaned.to_string(), format!("**/{cleaned}")]
    }
}
pub fn excluded_python_sources(sources: &[String], patterns: &[String]) -> bool {
    patterns
        .iter()
        .flat_map(|pattern| expand_gitignore_pattern(pattern))
        .flat_map(|base| [base.clone(), format!("{base}/**")])
        .any(|glob| sources.iter().any(|source| full_match(source, &glob)))
}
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
pub fn python_sources(project: &Project) -> Vec<&String> {
    project
        .files
        .iter()
        .filter(|path| path.ends_with(".py") || path.ends_with(".pyi"))
        .collect()
}
fn missing_sources<'a>(sources: &'a [String], normalized: &[String]) -> Vec<&'a String> {
    let exact: FxHashSet<&str> = normalized.iter().map(String::as_str).collect();
    let prefixes: Vec<String> = normalized
        .iter()
        .map(|target| format!("{}/", target.trim_end_matches('/')))
        .collect();
    sources
        .iter()
        .filter(|source| !exact.contains(source.as_str()))
        .filter(|source| !prefixes.iter().any(|prefix| source.starts_with(prefix)))
        .collect()
}
fn ensure_coverage(sources: &[String], targets: &[String], absolute_root: &str) -> Result<(), ConfigError> {
    let normalized: Vec<String> = targets
        .iter()
        .map(|target| normalize_target(target, absolute_root))
        .collect();
    if normalized.iter().any(|target| target == ".") {
        return Ok(());
    }
    let missing = missing_sources(sources, &normalized);
    if missing.is_empty() {
        return Ok(());
    }
    let joined = missing.iter().map(|path| path.as_str()).collect::<Vec<_>>().join(", ");
    Err(scope_error(format!(
        "annotation command does not cover discovered Python source: {joined}"
    )))
}
pub fn verify_source_scope(project: &Project, arguments: &[String], ruff: bool) -> Result<(), ConfigError> {
    let overridden = arguments.iter().any(|argument| {
        let name = argument.split('=').next().unwrap_or(argument);
        contains_word(SOURCE_OVERRIDES, name)
    });
    if arguments.iter().any(|argument| argument == "-") || overridden {
        return Err(scope_error(
            "annotation command checks stdin, inline code, or a module rather than repository paths",
        ));
    }
    let sources: Vec<String> = python_sources(project).into_iter().cloned().collect();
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
    ensure_coverage(&sources, &targets, &absolute_root)
}
fn scope_error(message: impl Into<String>) -> ConfigError {
    ConfigError::new("Makefile", message)
}
