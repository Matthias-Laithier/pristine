use std::error::Error;
use std::fmt;

use toml::Table;
use toml::Value;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractError {
    pub path: String,
    pub message: String,
}

impl ContractError {
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ContractError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl Error for ContractError {}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoundaryRule {
    pub source: String,
    pub forbid: Vec<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ForbiddenImportRule {
    pub module: String,
    pub reason: String,
    pub allow_in: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnershipRule {
    pub only_in: Vec<String>,
    pub calls: Vec<String>,
    pub imports: Vec<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Contract {
    pub source_path: Option<String>,
    pub root_dir: Option<String>,
    pub exclude: Vec<String>,
    pub service_dirs: Vec<String>,
    pub layers: Vec<String>,
    pub isolated: Vec<String>,
    pub boundaries: Vec<BoundaryRule>,
    pub forbidden_imports: Vec<ForbiddenImportRule>,
    pub path_files: Vec<String>,
    pub entrypoints: Vec<String>,
    pub ownership: Vec<OwnershipRule>,
}

impl Contract {
    pub fn has_architecture_rules(&self) -> bool {
        !(self.layers.is_empty()
            && self.isolated.is_empty()
            && self.boundaries.is_empty()
            && self.forbidden_imports.is_empty()
            && self.ownership.is_empty())
    }
}

pub type RepoContract = Contract;

fn check_keys(table: &Table, allowed: &[&str], path: &str, section: &str) -> Result<(), ContractError> {
    let mut unknown: Vec<&str> = table
        .keys()
        .map(String::as_str)
        .filter(|key| !allowed.contains(key))
        .collect();
    unknown.sort_unstable();
    if unknown.is_empty() {
        return Ok(());
    }
    Err(ContractError::new(
        path,
        format!("unknown key in {section}: {}", unknown.join(", ")),
    ))
}

fn string_list(table: &Table, key: &str, path: &str, section: &str) -> Result<Vec<String>, ContractError> {
    let Some(value) = table.get(key) else {
        return Ok(Vec::new());
    };
    let Value::Array(items) = value else {
        return Err(ContractError::new(
            path,
            format!("{section}.{key} must be a list of non-empty strings"),
        ));
    };
    items
        .iter()
        .map(|item| match item {
            Value::String(text) if !text.trim().is_empty() => Ok(text.trim().to_string()),
            _ => Err(ContractError::new(
                path,
                format!("{section}.{key} must be a list of non-empty strings"),
            )),
        })
        .collect()
}

fn required_string(table: &Table, key: &str, path: &str, section: &str) -> Result<String, ContractError> {
    match table.get(key) {
        Some(Value::String(value)) if !value.trim().is_empty() => Ok(value.trim().to_string()),
        _ => Err(ContractError::new(
            path,
            format!("{section}.{key} must be a non-empty string"),
        )),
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
    let Some(value) = table.get(key) else {
        return Ok(Vec::new());
    };
    let Value::Array(items) = value else {
        return Err(ContractError::new(path, format!("{key} must be a list of tables")));
    };
    items
        .iter()
        .map(|item| match item {
            Value::Table(entry) => Ok(entry),
            _ => Err(ContractError::new(path, format!("{key} must be a list of tables"))),
        })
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
    let boundaries = table_list(raw, "boundaries", path)?
        .into_iter()
        .enumerate()
        .map(|(index, entry)| parse_boundary(entry, path, index))
        .collect::<Result<Vec<_>, _>>()?;
    let forbidden_imports = table_list(raw, "forbidden_imports", path)?
        .into_iter()
        .enumerate()
        .map(|(index, entry)| parse_forbidden_import(entry, path, index))
        .collect::<Result<Vec<_>, _>>()?;
    let ownership = table_list(raw, "ownership", path)?
        .into_iter()
        .enumerate()
        .map(|(index, entry)| parse_ownership(entry, path, index))
        .collect::<Result<Vec<_>, _>>()?;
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
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Contract, ContractError> {
        let document = text.parse::<Value>().expect("valid test TOML");
        parse_contract(document.as_table().expect("TOML table"), "pristine.toml", Some("/repo"))
    }

    #[test]
    fn parses_every_contract_field_and_trims_strings() {
        let contract = parse(
            r#"
exclude = [" generated/** "]
service_dirs = ["adapters"]
layers = ["api", "domain"]
isolated = ["features/*"]
path_files = ["src/paths.py"]
entrypoints = ["src/main.py"]

[[boundaries]]
from = " src/domain/** "
forbid = ["src/api/**"]
reason = " keep domain pure "

[[forbidden_imports]]
module = " requests "
reason = " use httpx "
allow_in = ["adapters/**"]

[[ownership]]
only_in = ["src/db/**"]
calls = ["connect"]
imports = ["sqlite3"]
reason = " database only "
"#,
        )
        .expect("valid contract");

        assert_eq!(contract.source_path.as_deref(), Some("pristine.toml"));
        assert_eq!(contract.root_dir.as_deref(), Some("/repo"));
        assert_eq!(contract.exclude, ["generated/**"]);
        assert_eq!(contract.service_dirs, ["adapters"]);
        assert_eq!(contract.layers, ["api", "domain"]);
        assert_eq!(contract.isolated, ["features/*"]);
        assert_eq!(contract.path_files, ["src/paths.py"]);
        assert_eq!(contract.entrypoints, ["src/main.py"]);
        assert_eq!(contract.boundaries[0].source, "src/domain/**");
        assert_eq!(contract.boundaries[0].forbid, ["src/api/**"]);
        assert_eq!(contract.boundaries[0].reason, "keep domain pure");
        assert_eq!(contract.forbidden_imports[0].module, "requests");
        assert_eq!(contract.forbidden_imports[0].allow_in, ["adapters/**"]);
        assert_eq!(contract.ownership[0].only_in, ["src/db/**"]);
        assert_eq!(contract.ownership[0].calls, ["connect"]);
        assert_eq!(contract.ownership[0].imports, ["sqlite3"]);
        assert!(contract.has_architecture_rules());
    }

    #[test]
    fn empty_contract_has_no_architecture_rules() {
        let contract = parse("").expect("empty contract");
        assert!(!contract.has_architecture_rules());
        assert!(contract.boundaries.is_empty());
        assert!(contract.ownership.is_empty());
    }

    #[test]
    fn reports_sorted_unknown_keys() {
        let error = parse("zeta = 1\nalpha = 2\n").expect_err("unknown keys");
        assert_eq!(error.path, "pristine.toml");
        assert_eq!(error.message, "unknown key in pristine contract: alpha, zeta");
        assert_eq!(error.to_string(), error.message);
    }

    #[test]
    fn validates_top_level_string_lists() {
        for text in ["exclude = 123\n", "layers = [\"ok\", \" \"]\n", "isolated = [1]\n"] {
            let error = parse(text).expect_err("invalid list");
            assert!(error.message.ends_with("must be a list of non-empty strings"));
        }
        let error = parse("exclude = 123\n").expect_err("invalid exclude");
        assert_eq!(
            error.message,
            "pristine contract.exclude must be a list of non-empty strings"
        );
    }

    #[test]
    fn validates_boundary_rules_verbatim() {
        let cases = [
            (
                "[[boundaries]]\nfrom = \"a\"\nforbid = []\n",
                "boundaries[0].forbid must list at least one glob pattern",
            ),
            (
                "[[boundaries]]\nforbid = [\"b\"]\n",
                "boundaries[0].from must be a non-empty string",
            ),
            (
                "[[boundaries]]\nfrom = \"a\"\nforbid = \"b\"\n",
                "boundaries[0].forbid must be a list of non-empty strings",
            ),
            (
                "[[boundaries]]\nfrom = \"a\"\nforbid = [\"b\"]\nreason = 1\n",
                "boundaries[0].reason must be a string",
            ),
            (
                "[[boundaries]]\nfrom = \"a\"\nforbid = [\"b\"]\nextra = true\n",
                "unknown key in boundaries[0]: extra",
            ),
        ];
        for (text, message) in cases {
            assert_eq!(parse(text).expect_err("invalid boundary").message, message);
        }
    }

    #[test]
    fn validates_forbidden_import_and_ownership_rules() {
        let forbidden = parse("[[forbidden_imports]]\nreason = \"x\"\n").expect_err("missing module");
        assert_eq!(
            forbidden.message,
            "forbidden_imports[0].module must be a non-empty string"
        );
        let ownership = parse("[[ownership]]\ncalls = [\"f\"]\n").expect_err("missing only_in");
        assert_eq!(
            ownership.message,
            "ownership[0].only_in must list at least one glob pattern"
        );
        let ownership = parse("[[ownership]]\nonly_in = [\"db/**\"]\n").expect_err("missing actions");
        assert_eq!(
            ownership.message,
            "ownership[0] must list at least one of calls or imports"
        );
    }

    #[test]
    fn validates_table_lists() {
        let error = parse("boundaries = 1\n").expect_err("invalid boundaries");
        assert_eq!(error.message, "boundaries must be a list of tables");
        let error = parse("ownership = [1]\n").expect_err("invalid ownership");
        assert_eq!(error.message, "ownership must be a list of tables");
    }
}
