use crate::checks::core::placement::common::{absolute_path, disk_path};
use crate::contract::{Contract, contract_relative, load_contract, matches_glob};

const SERVICES_DIRECTORY: &str = "services";

pub(super) fn load_optional_contract(paths: &[String], base: &str) -> Option<Contract> {
    let anchor = paths
        .iter()
        .map(|path| disk_path(base, path))
        .find(|path| path.exists())
        .unwrap_or_else(|| disk_path(base, "."));
    load_contract(Some(&anchor)).ok()
}

fn matches_service_entry(absolute: &str, entry: &str, parts: &[&str], contract: &Contract) -> bool {
    let cleaned = entry.trim().trim_matches('/');
    if cleaned.is_empty() {
        return false;
    }
    if !cleaned.contains('/') && !cleaned.contains('*') {
        return parts.contains(&cleaned);
    }
    matches_glob(&contract_relative(absolute, contract.root_dir.as_deref()), cleaned)
}

pub(super) fn in_service_dir(base: &str, path: &str, file_dir: &str, contract: Option<&Contract>) -> bool {
    let parts: Vec<&str> = file_dir
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.contains(&SERVICES_DIRECTORY) {
        return true;
    }
    let Some(contract) = contract.filter(|contract| !contract.service_dirs.is_empty()) else {
        return false;
    };
    let absolute = absolute_path(base, path);
    contract
        .service_dirs
        .iter()
        .any(|entry| matches_service_entry(&absolute, entry, &parts, contract))
}
