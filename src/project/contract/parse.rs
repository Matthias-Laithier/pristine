use std::collections::BTreeSet;

use serde_json::{Map, Value};

use super::{BoundaryRule, ContractError, OwnershipRule, RepoContract, error};
use crate::project::repository::paths::contains_word;

const TOP_LEVEL_KEYS: &str =
    "exclude service_dirs layers isolated boundaries forbidden_imports path_files entrypoints ownership";
const BOUNDARY_KEYS: &str = "from forbid reason";
const FORBIDDEN_IMPORT_KEYS: &str = "module reason allow_in";
const OWNERSHIP_KEYS: &str = "only_in calls imports reason";
fn list_error(path: &str, section: &str, key: &str) -> ContractError {
    error(path, format!("{section}.{key} must be a list of non-empty strings"))
}
fn table_error(path: &str, key: &str) -> ContractError {
    error(path, format!("{key} must be a list of tables"))
}
fn string_list(table: &Map<String, Value>, key: &str, path: &str, section: &str) -> Result<Vec<String>, ContractError> {
    let Some(value) = table.get(key) else {
        return Ok(Vec::new());
    };
    let Value::Array(items) = value else {
        return Err(list_error(path, section, key));
    };
    items
        .iter()
        .map(|item| match item {
            Value::String(text) if !text.trim().is_empty() => Ok(text.trim().to_string()),
            _ => Err(list_error(path, section, key)),
        })
        .collect()
}
fn required_string(table: &Map<String, Value>, key: &str, path: &str, section: &str) -> Result<String, ContractError> {
    match table.get(key) {
        Some(Value::String(value)) if !value.trim().is_empty() => Ok(value.trim().to_string()),
        _ => Err(error(path, format!("{section}.{key} must be a non-empty string"))),
    }
}
fn optional_string(table: &Map<String, Value>, key: &str, path: &str, section: &str) -> Result<String, ContractError> {
    match table.get(key) {
        None => Ok(String::new()),
        Some(Value::String(value)) => Ok(value.trim().to_string()),
        Some(_) => Err(error(path, format!("{section}.{key} must be a string"))),
    }
}
fn check_keys(table: &Map<String, Value>, allowed: &str, path: &str, section: &str) -> Result<(), ContractError> {
    let unknown: BTreeSet<String> = table
        .keys()
        .filter(|key| !contains_word(allowed, key.as_str()))
        .cloned()
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    let joined = unknown.into_iter().collect::<Vec<_>>().join(", ");
    Err(error(path, format!("unknown key in {section}: {joined}")))
}
fn table_list(table: &Map<String, Value>, key: &str, path: &str) -> Result<Vec<Map<String, Value>>, ContractError> {
    let Some(value) = table.get(key) else {
        return Ok(Vec::new());
    };
    let Value::Array(items) = value else {
        return Err(table_error(path, key));
    };
    items
        .iter()
        .map(|item| match item {
            Value::Object(entry) => Ok(entry.clone()),
            _ => Err(table_error(path, key)),
        })
        .collect()
}
fn boundary_rule(index: usize, entry: &Map<String, Value>, path: &str) -> Result<BoundaryRule, ContractError> {
    let section = format!("boundaries[{index}]");
    check_keys(entry, BOUNDARY_KEYS, path, &section)?;
    let source = required_string(entry, "from", path, &section)?;
    let forbid = string_list(entry, "forbid", path, &section)?;
    if forbid.is_empty() {
        return Err(error(
            path,
            format!("{section}.forbid must list at least one glob pattern"),
        ));
    }
    optional_string(entry, "reason", path, &section)?;
    Ok(BoundaryRule { source, forbid })
}
fn boundaries(raw: &Map<String, Value>, path: &str) -> Result<Vec<BoundaryRule>, ContractError> {
    table_list(raw, "boundaries", path)?
        .iter()
        .enumerate()
        .map(|(index, entry)| boundary_rule(index, entry, path))
        .collect()
}
fn forbidden_import(index: usize, entry: &Map<String, Value>, path: &str) -> Result<(), ContractError> {
    let section = format!("forbidden_imports[{index}]");
    check_keys(entry, FORBIDDEN_IMPORT_KEYS, path, &section)?;
    required_string(entry, "module", path, &section)?;
    optional_string(entry, "reason", path, &section)?;
    string_list(entry, "allow_in", path, &section)?;
    Ok(())
}
fn forbidden_imports(raw: &Map<String, Value>, path: &str) -> Result<(), ContractError> {
    for (index, entry) in table_list(raw, "forbidden_imports", path)?.iter().enumerate() {
        forbidden_import(index, entry, path)?;
    }
    Ok(())
}
fn ownership_rule(index: usize, entry: &Map<String, Value>, path: &str) -> Result<OwnershipRule, ContractError> {
    let section = format!("ownership[{index}]");
    check_keys(entry, OWNERSHIP_KEYS, path, &section)?;
    let only_in = string_list(entry, "only_in", path, &section)?;
    if only_in.is_empty() {
        return Err(error(
            path,
            format!("{section}.only_in must list at least one glob pattern"),
        ));
    }
    let calls = string_list(entry, "calls", path, &section)?;
    let imports = string_list(entry, "imports", path, &section)?;
    if calls.is_empty() && imports.is_empty() {
        return Err(error(
            path,
            format!("{section} must list at least one of calls or imports"),
        ));
    }
    optional_string(entry, "reason", path, &section)?;
    Ok(OwnershipRule { only_in })
}
fn ownership(raw: &Map<String, Value>, path: &str) -> Result<Vec<OwnershipRule>, ContractError> {
    table_list(raw, "ownership", path)?
        .iter()
        .enumerate()
        .map(|(index, entry)| ownership_rule(index, entry, path))
        .collect()
}
pub fn parse_contract(
    raw: &Map<String, Value>,
    path: &str,
    root_dir: Option<&str>,
) -> Result<RepoContract, ContractError> {
    check_keys(raw, TOP_LEVEL_KEYS, path, "pristine contract")?;
    let boundaries = boundaries(raw, path)?;
    forbidden_imports(raw, path)?;
    let ownership = ownership(raw, path)?;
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
