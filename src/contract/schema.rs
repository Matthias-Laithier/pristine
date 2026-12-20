use toml::{Table, Value};

pub use super::models::{BoundaryRule, Contract, ContractError, ForbiddenImportRule, OwnershipRule, RepoContract};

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

fn check_keys(table: &Table, allowed: &[&str], path: &str, section: &str) -> Result<(), ContractError> {
    let mut unknown: Vec<&str> = table
        .keys()
        .map(String::as_str)
        .filter(|key| !allowed.contains(key))
        .collect();
    unknown.sort_unstable();
    unknown
        .is_empty()
        .then_some(())
        .ok_or_else(|| ContractError::new(path, format!("unknown key in {section}: {}", unknown.join(", "))))
}

fn string_list(table: &Table, key: &str, path: &str, section: &str) -> Result<Vec<String>, ContractError> {
    let message = format!("{section}.{key} must be a list of non-empty strings");
    let items = match table.get(key) {
        None => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        _ => return Err(ContractError::new(path, message.clone())),
    };
    items
        .iter()
        .map(|item| match item {
            Value::String(text) if !text.trim().is_empty() => Ok(text.trim().to_string()),
            _ => Err(ContractError::new(path, message.clone())),
        })
        .collect()
}

fn required_string(table: &Table, key: &str, path: &str, section: &str) -> Result<String, ContractError> {
    let message = format!("{section}.{key} must be a non-empty string");
    match table.get(key) {
        Some(Value::String(value)) if !value.trim().is_empty() => Ok(value.trim().to_string()),
        _ => Err(ContractError::new(path, message)),
    }
}

fn optional_string(table: &Table, key: &str, path: &str, section: &str) -> Result<String, ContractError> {
    match table.get(key) {
        None => Ok(String::new()),
        Some(Value::String(value)) => Ok(value.trim().to_string()),
        _ => Err(ContractError::new(path, format!("{section}.{key} must be a string"))),
    }
}

fn table_list<'a>(table: &'a Table, key: &str, path: &str) -> Result<Vec<&'a Table>, ContractError> {
    let message = format!("{key} must be a list of tables");
    let items = match table.get(key) {
        None => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        _ => return Err(ContractError::new(path, message.clone())),
    };
    items
        .iter()
        .map(|item| match item {
            Value::Table(entry) => Ok(entry),
            _ => Err(ContractError::new(path, message.clone())),
        })
        .collect()
}

fn parse_rules<T>(
    raw: &Table,
    key: &str,
    path: &str,
    parse: fn(&Table, &str, usize) -> Result<T, ContractError>,
) -> Result<Vec<T>, ContractError> {
    table_list(raw, key, path)?
        .into_iter()
        .enumerate()
        .map(|(index, entry)| parse(entry, path, index))
        .collect()
}

fn parse_boundary(entry: &Table, path: &str, index: usize) -> Result<BoundaryRule, ContractError> {
    let section = format!("boundaries[{index}]");
    check_keys(entry, BOUNDARY_KEYS, path, &section)?;
    let source = required_string(entry, "from", path, &section)?;
    let forbid = string_list(entry, "forbid", path, &section)?;
    if forbid.is_empty() {
        return Err(ContractError::new(
            path,
            format!("{section}.forbid must list at least one glob pattern"),
        ));
    }
    Ok(BoundaryRule {
        source,
        forbid,
        reason: optional_string(entry, "reason", path, &section)?,
    })
}

fn parse_forbidden_import(entry: &Table, path: &str, index: usize) -> Result<ForbiddenImportRule, ContractError> {
    let section = format!("forbidden_imports[{index}]");
    check_keys(entry, FORBIDDEN_IMPORT_KEYS, path, &section)?;
    Ok(ForbiddenImportRule {
        module: required_string(entry, "module", path, &section)?,
        reason: optional_string(entry, "reason", path, &section)?,
        allow_in: string_list(entry, "allow_in", path, &section)?,
    })
}

fn parse_ownership(entry: &Table, path: &str, index: usize) -> Result<OwnershipRule, ContractError> {
    let section = format!("ownership[{index}]");
    check_keys(entry, OWNERSHIP_KEYS, path, &section)?;
    let only_in = string_list(entry, "only_in", path, &section)?;
    if only_in.is_empty() {
        return Err(ContractError::new(
            path,
            format!("{section}.only_in must list at least one glob pattern"),
        ));
    }
    let calls = string_list(entry, "calls", path, &section)?;
    let imports = string_list(entry, "imports", path, &section)?;
    if calls.is_empty() && imports.is_empty() {
        return Err(ContractError::new(
            path,
            format!("{section} must list at least one of calls or imports"),
        ));
    }
    Ok(OwnershipRule {
        only_in,
        calls,
        imports,
        reason: optional_string(entry, "reason", path, &section)?,
    })
}

pub fn parse_contract(raw: &Table, path: &str, root_dir: Option<&str>) -> Result<Contract, ContractError> {
    check_keys(raw, TOP_LEVEL_KEYS, path, "pristine contract")?;
    let boundaries = parse_rules(raw, "boundaries", path, parse_boundary)?;
    let forbidden_imports = parse_rules(raw, "forbidden_imports", path, parse_forbidden_import)?;
    let ownership = parse_rules(raw, "ownership", path, parse_ownership)?;
    Ok(Contract {
        source_path: Some(path.to_string()),
        root_dir: root_dir.map(str::to_string),
        exclude: string_list(raw, "exclude", path, "pristine contract")?,
        service_dirs: string_list(raw, "service_dirs", path, "pristine contract")?,
        layers: string_list(raw, "layers", path, "pristine contract")?,
        isolated: string_list(raw, "isolated", path, "pristine contract")?,
        boundaries,
        forbidden_imports,
        path_files: string_list(raw, "path_files", path, "pristine contract")?,
        entrypoints: string_list(raw, "entrypoints", path, "pristine contract")?,
        ownership,
    })
}

#[cfg(test)]
#[path = "schema_tests.rs"]
mod tests;
