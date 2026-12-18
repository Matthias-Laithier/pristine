mod parse;

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::project::repository::manifests::parse_toml;
use crate::project::repository::paths::relative_display;
pub use parse::parse_contract;

pub const CONTRACT_FILE: &str = "pristine.toml";
pub const PYPROJECT_FILE: &str = "pyproject.toml";
#[derive(Debug, Clone)]
pub struct BoundaryRule {
    pub source: String,
    pub forbid: Vec<String>,
}
#[derive(Debug, Clone)]
pub struct OwnershipRule {
    pub only_in: Vec<String>,
}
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
fn error(path: &str, message: String) -> ContractError {
    ContractError {
        path: path.to_string(),
        message,
    }
}
fn read_document(file: &Path, shown: &str) -> Result<Map<String, Value>, ContractError> {
    let bytes =
        fs::read(file).map_err(|read_error| error(shown, format!("could not read {shown}: {}", read_error.kind())))?;
    let text = String::from_utf8(bytes).map_err(|_| error(shown, format!("invalid UTF-8 in {shown}")))?;
    parse_toml(&text).map_err(|parse_error| error(shown, format!("invalid TOML in {shown}: {parse_error}")))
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
fn shown_file(file: &Path, current: &str) -> String {
    let real = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    relative_display(&real.to_string_lossy().replace('\\', "/"), current)
}
fn parse_file(file: &Path, shown: &str, root: &str) -> Result<RepoContract, ContractError> {
    let document = read_document(file, shown)?;
    parse_contract(&document, shown, Some(root))
}
fn pyproject_section(document: &Map<String, Value>, shown: &str) -> Result<Option<Map<String, Value>>, ContractError> {
    let Some(Value::Object(tool)) = document.get("tool") else {
        return Ok(None);
    };
    match tool.get("pristine") {
        Some(Value::Object(section)) => Ok(Some(section.clone())),
        Some(_) => Err(error(shown, "[tool.pristine] must be a TOML table".to_string())),
        None => Ok(None),
    }
}
fn contract_in_directory(directory: &Path) -> Result<Option<RepoContract>, ContractError> {
    let current = std::env::current_dir().unwrap_or_default();
    let current_text = current.to_string_lossy().replace('\\', "/");
    let root_dir = directory.to_string_lossy().replace('\\', "/");
    let dedicated = directory.join(CONTRACT_FILE);
    if is_regular_file(&dedicated) {
        let shown = shown_file(&dedicated, &current_text);
        return parse_file(&dedicated, &shown, &root_dir).map(Some);
    }
    let pyproject = directory.join(PYPROJECT_FILE);
    if !is_regular_file(&pyproject) {
        return Ok(None);
    }
    let shown = shown_file(&pyproject, &current_text);
    let document = read_document(&pyproject, &shown)?;
    let Some(section) = pyproject_section(&document, &shown)? else {
        return Ok(None);
    };
    parse_contract(&section, &shown, Some(&root_dir)).map(Some)
}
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
    include!("tests/contract.rs");
}
