//! Local repository contract loading for project inspection.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::project::repository::manifests::parse_toml;
use crate::project::repository::paths::relative_display;

pub const CONTRACT_FILE: &str = "pristine.toml";
pub const PYPROJECT_FILE: &str = "pyproject.toml";

const TOP_LEVEL_KEYS: &[&str] = &[
    "exclude",
    "service_dirs",
    "layers",
    "isolated",
    "boundaries",
    "forbidden_imports",
    "path_files",
    "entrypoints",
    "ownership",
];
const BOUNDARY_KEYS: &[&str] = &["from", "forbid", "reason"];
const FORBIDDEN_IMPORT_KEYS: &[&str] = &["module", "reason", "allow_in"];
const OWNERSHIP_KEYS: &[&str] = &["only_in", "calls", "imports", "reason"];

#[derive(Debug, Clone)]
pub struct BoundaryRule {
    pub source: String,
    pub forbid: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct OwnershipRule {
    pub only_in: Vec<String>,
}

/// Repository contract subset used by project checks.
#[derive(Debug, Clone, Default)]
pub struct RepoContract {
    pub source_path: Option<String>,
    pub root_dir: Option<String>,
    pub exclude: Vec<String>,
    pub isolated: Vec<String>,
    pub boundaries: Vec<BoundaryRule>,
    pub ownership: Vec<OwnershipRule>,
}

#[derive(Debug, Clone)]
pub struct ContractError {
    pub path: String,
    pub message: String,
}

fn string_list(table: &Map<String, Value>, key: &str, path: &str, section: &str) -> Result<Vec<String>, ContractError> {
    let Some(value) = table.get(key) else {
        return Ok(Vec::new());
    };
    let Value::Array(items) = value else {
        return Err(ContractError {
            path: path.to_string(),
            message: format!("{section}.{key} must be a list of non-empty strings"),
        });
    };
    let mut strings = Vec::with_capacity(items.len());
    for item in items {
        match item {
            Value::String(text) if !text.trim().is_empty() => strings.push(text.trim().to_string()),
            _ => {
                return Err(ContractError {
                    path: path.to_string(),
                    message: format!("{section}.{key} must be a list of non-empty strings"),
                });
            }
        }
    }
    Ok(strings)
}

fn required_string(table: &Map<String, Value>, key: &str, path: &str, section: &str) -> Result<String, ContractError> {
    match table.get(key) {
        Some(Value::String(value)) if !value.trim().is_empty() => Ok(value.trim().to_string()),
        _ => Err(ContractError {
            path: path.to_string(),
            message: format!("{section}.{key} must be a non-empty string"),
        }),
    }
}

fn optional_string(table: &Map<String, Value>, key: &str, path: &str, section: &str) -> Result<String, ContractError> {
    match table.get(key) {
        None => Ok(String::new()),
        Some(Value::String(value)) => Ok(value.trim().to_string()),
        Some(_) => Err(ContractError {
            path: path.to_string(),
            message: format!("{section}.{key} must be a string"),
        }),
    }
}

fn check_keys(table: &Map<String, Value>, allowed: &[&str], path: &str, section: &str) -> Result<(), ContractError> {
    let unknown: Vec<String> = table
        .keys()
        .filter(|key| !allowed.contains(&key.as_str()))
        .cloned()
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    let sorted: BTreeSet<String> = unknown.into_iter().collect();
    let joined = sorted.into_iter().collect::<Vec<_>>().join(", ");
    Err(ContractError {
        path: path.to_string(),
        message: format!("unknown key in {section}: {joined}"),
    })
}

fn table_list(table: &Map<String, Value>, key: &str, path: &str) -> Result<Vec<Map<String, Value>>, ContractError> {
    let Some(value) = table.get(key) else {
        return Ok(Vec::new());
    };
    let Value::Array(items) = value else {
        return Err(ContractError {
            path: path.to_string(),
            message: format!("{key} must be a list of tables"),
        });
    };
    let mut tables = Vec::with_capacity(items.len());
    for item in items {
        match item {
            Value::Object(entry) => tables.push(entry.clone()),
            _ => {
                return Err(ContractError {
                    path: path.to_string(),
                    message: format!("{key} must be a list of tables"),
                });
            }
        }
    }
    Ok(tables)
}

/// Validate and parse a contract document.
pub fn parse_contract(
    raw: &Map<String, Value>,
    path: &str,
    root_dir: Option<&str>,
) -> Result<RepoContract, ContractError> {
    check_keys(raw, TOP_LEVEL_KEYS, path, "pristine contract")?;
    let mut boundaries = Vec::new();
    for (index, entry) in table_list(raw, "boundaries", path)?.iter().enumerate() {
        let section = format!("boundaries[{index}]");
        check_keys(entry, BOUNDARY_KEYS, path, &section)?;
        let source = required_string(entry, "from", path, &section)?;
        let forbid = string_list(entry, "forbid", path, &section)?;
        if forbid.is_empty() {
            return Err(ContractError {
                path: path.to_string(),
                message: format!("{section}.forbid must list at least one glob pattern"),
            });
        }
        optional_string(entry, "reason", path, &section)?;
        boundaries.push(BoundaryRule { source, forbid });
    }
    for (index, entry) in table_list(raw, "forbidden_imports", path)?.iter().enumerate() {
        let section = format!("forbidden_imports[{index}]");
        check_keys(entry, FORBIDDEN_IMPORT_KEYS, path, &section)?;
        required_string(entry, "module", path, &section)?;
        optional_string(entry, "reason", path, &section)?;
        string_list(entry, "allow_in", path, &section)?;
    }
    let mut ownership = Vec::new();
    for (index, entry) in table_list(raw, "ownership", path)?.iter().enumerate() {
        let section = format!("ownership[{index}]");
        check_keys(entry, OWNERSHIP_KEYS, path, &section)?;
        let only_in = string_list(entry, "only_in", path, &section)?;
        if only_in.is_empty() {
            return Err(ContractError {
                path: path.to_string(),
                message: format!("{section}.only_in must list at least one glob pattern"),
            });
        }
        let calls = string_list(entry, "calls", path, &section)?;
        let imports = string_list(entry, "imports", path, &section)?;
        if calls.is_empty() && imports.is_empty() {
            return Err(ContractError {
                path: path.to_string(),
                message: format!("{section} must list at least one of calls or imports"),
            });
        }
        optional_string(entry, "reason", path, &section)?;
        ownership.push(OwnershipRule { only_in });
    }
    let exclude = string_list(raw, "exclude", path, "pristine contract")?;
    string_list(raw, "service_dirs", path, "pristine contract")?;
    string_list(raw, "layers", path, "pristine contract")?;
    let isolated = string_list(raw, "isolated", path, "pristine contract")?;
    string_list(raw, "path_files", path, "pristine contract")?;
    string_list(raw, "entrypoints", path, "pristine contract")?;
    Ok(RepoContract {
        source_path: Some(path.to_string()),
        root_dir: root_dir.map(str::to_string),
        exclude,
        isolated,
        boundaries,
        ownership,
    })
}

fn read_document(file: &Path, shown: &str) -> Result<Map<String, Value>, ContractError> {
    let bytes = fs::read(file).map_err(|error| ContractError {
        path: shown.to_string(),
        message: format!("could not read {shown}: {}", error.kind()),
    })?;
    let text = String::from_utf8(bytes).map_err(|_| ContractError {
        path: shown.to_string(),
        message: format!("invalid UTF-8 in {shown}"),
    })?;
    parse_toml(&text).map_err(|error| ContractError {
        path: shown.to_string(),
        message: format!("invalid TOML in {shown}: {error}"),
    })
}

fn is_regular_file(path: &Path) -> bool {
    fs::metadata(path).map(|metadata| metadata.is_file()).unwrap_or(false)
}

fn repository_root(directory: &Path) -> Option<PathBuf> {
    directory
        .ancestors()
        .find(|candidate| candidate.join(".git").exists())
        .map(Path::to_path_buf)
}

fn search_directories(start: &Path) -> Vec<PathBuf> {
    let resolved = fs::canonicalize(start).unwrap_or_else(|_| start.to_path_buf());
    let directory = if resolved.is_dir() {
        resolved
    } else {
        resolved.parent().map(Path::to_path_buf).unwrap_or(resolved)
    };
    let git_root = repository_root(&directory);
    let mut directories = Vec::new();
    for candidate in directory.ancestors() {
        directories.push(candidate.to_path_buf());
        if git_root.as_deref() == Some(candidate) {
            break;
        }
    }
    directories
}

fn contract_in_directory(directory: &Path) -> Result<Option<RepoContract>, ContractError> {
    let current = std::env::current_dir().unwrap_or_default();
    let current_text = current.to_string_lossy().replace('\\', "/");
    let root_dir = directory.to_string_lossy().replace('\\', "/");
    let dedicated = directory.join(CONTRACT_FILE);
    if is_regular_file(&dedicated) {
        let real = fs::canonicalize(&dedicated).unwrap_or_else(|_| dedicated.clone());
        let shown = relative_display(&real.to_string_lossy().replace('\\', "/"), &current_text);
        let document = read_document(&dedicated, &shown)?;
        return parse_contract(&document, &shown, Some(&root_dir)).map(Some);
    }
    let pyproject = directory.join(PYPROJECT_FILE);
    if !is_regular_file(&pyproject) {
        return Ok(None);
    }
    let real = fs::canonicalize(&pyproject).unwrap_or_else(|_| pyproject.clone());
    let shown = relative_display(&real.to_string_lossy().replace('\\', "/"), &current_text);
    let document = read_document(&pyproject, &shown)?;
    let section = match document.get("tool") {
        Some(Value::Object(tool)) => match tool.get("pristine") {
            Some(Value::Object(section)) => section.clone(),
            Some(_) => {
                return Err(ContractError {
                    path: shown,
                    message: "[tool.pristine] must be a TOML table".to_string(),
                });
            }
            None => return Ok(None),
        },
        _ => return Ok(None),
    };
    parse_contract(&section, &shown, Some(&root_dir)).map(Some)
}

/// Find and parse the closest repository contract, if any.
pub fn load_contract(start: &Path) -> Result<RepoContract, ContractError> {
    for directory in search_directories(start) {
        if let Some(contract) = contract_in_directory(&directory)? {
            return Ok(contract);
        }
    }
    Ok(RepoContract::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests_support::TempProject;

    fn parse(text: &str) -> Result<RepoContract, ContractError> {
        let document = parse_toml(text).expect("valid TOML");
        parse_contract(&document, "pristine.toml", Some("/repo"))
    }

    fn error(text: &str) -> String {
        parse(text).expect_err("contract error").message
    }

    #[test]
    fn full_contract_collects_rule_globs() {
        let contract = parse(
            "exclude = [\"generated\"]\nservice_dirs = [\"services\"]\nlayers = [\"domain\"]\nisolated = [\"src/features/*\"]\n[[boundaries]]\nfrom = \"src/domain/**\"\nforbid = [\"src/web/**\"]\nreason = \"layering\"\n[[ownership]]\nonly_in = [\"src/db/**\"]\ncalls = [\"execute\"]\nimports = [\"sqlite3\"]\n",
        )
        .expect("valid contract");
        assert_eq!(contract.exclude, vec!["generated"]);
        assert_eq!(contract.isolated, vec!["src/features/*"]);
        assert_eq!(contract.boundaries.len(), 1);
        assert_eq!(contract.boundaries[0].forbid, vec!["src/web/**"]);
        assert_eq!(contract.ownership[0].only_in, vec!["src/db/**"]);
    }

    #[test]
    fn unknown_and_malformed_keys_are_rejected() {
        assert_eq!(
            error("unknown_option = true\n"),
            "unknown key in pristine contract: unknown_option"
        );
        assert_eq!(
            error("[[boundaries]]\nfrom = \"src/**\"\nforbid = [\"web/**\"]\nextra = 1\n"),
            "unknown key in boundaries[0]: extra"
        );
        assert_eq!(
            error("exclude = \"src\"\n"),
            "pristine contract.exclude must be a list of non-empty strings"
        );
        assert_eq!(
            error("service_dirs = [1]\n"),
            "pristine contract.service_dirs must be a list of non-empty strings"
        );
        assert_eq!(error("boundaries = \"src\"\n"), "boundaries must be a list of tables");
    }

    #[test]
    fn boundary_and_ownership_requirements_are_enforced() {
        assert_eq!(
            error("[[boundaries]]\nforbid = [\"web/**\"]\n"),
            "boundaries[0].from must be a non-empty string"
        );
        assert_eq!(
            error("[[boundaries]]\nfrom = \"src/**\"\nforbid = []\n"),
            "boundaries[0].forbid must list at least one glob pattern"
        );
        assert_eq!(
            error("[[boundaries]]\nfrom = \"src/**\"\nforbid = [\"web/**\"]\nreason = 1\n"),
            "boundaries[0].reason must be a string"
        );
        assert_eq!(
            error("[[ownership]]\nonly_in = []\nimports = [\"os\"]\n"),
            "ownership[0].only_in must list at least one glob pattern"
        );
        assert_eq!(
            error("[[ownership]]\nonly_in = [\"src/**\"]\n"),
            "ownership[0] must list at least one of calls or imports"
        );
        assert_eq!(
            error("[[forbidden_imports]]\nreason = \"x\"\n"),
            "forbidden_imports[0].module must be a non-empty string"
        );
    }

    #[test]
    fn pyproject_section_is_loaded_and_must_be_a_table() {
        let project = TempProject::new();
        project.write(
            "pyproject.toml",
            "[project]\nname = \"app\"\n[tool.pristine]\nisolated = [\"src/feature/*\"]\n",
        );
        let contract = load_contract(&project.path()).expect("contract");
        assert_eq!(contract.isolated, vec!["src/feature/*"]);
        assert!(
            contract
                .source_path
                .as_deref()
                .is_some_and(|path| path.ends_with("pyproject.toml"))
        );

        project.write("pyproject.toml", "[tool]\npristine = \"yes\"\n");
        let error = load_contract(&project.path()).expect_err("invalid section");
        assert_eq!(error.message, "[tool.pristine] must be a TOML table");
    }

    #[test]
    fn dedicated_file_wins_over_pyproject() {
        let project = TempProject::new();
        project.write("pristine.toml", "isolated = [\"src/**\"]\n");
        project.write("pyproject.toml", "[tool.pristine]\nisolated = [\"web/**\"]\n");
        let contract = load_contract(&project.path()).expect("contract");
        assert!(
            contract
                .source_path
                .as_deref()
                .is_some_and(|path| path.ends_with("pristine.toml"))
        );
        assert_eq!(contract.isolated, vec!["src/**"]);
    }

    #[test]
    fn absent_contract_is_empty() {
        let project = TempProject::new();
        project.write("pyproject.toml", "[project]\nname = \"app\"\n");
        let contract = load_contract(&project.path()).expect("contract");
        assert!(contract.source_path.is_none());
        assert!(contract.isolated.is_empty());
    }

    #[test]
    fn invalid_toml_is_reported_once_on_the_first_line() {
        let project = TempProject::new();
        project.write("pristine.toml", "exclude = [\n");
        let error = load_contract(&project.path()).expect_err("invalid TOML");
        assert!(error.message.contains("invalid TOML in "));
        assert!(!error.message.contains('\n'));
    }
}
