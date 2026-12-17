//! ESLint configuration discovery and flat-config preset classification.

use serde_json::{Map, Value};

use crate::project::repository::loading::Project;
use crate::project::repository::manifests::{Manifest, table};
use crate::project::strictness::strictness::UnverifiedConfigError;

pub const SUPPORTED_CONFIG: &str = ".eslintrc.json";
pub const PACKAGE_CONFIG: &str = "package.json";
const PACKAGE_CONFIG_KEY: &str = "eslintConfig";
pub const SUPPORTED_FLAT_CONFIGS: &[&str] = &[
    "eslint.config.js",
    "eslint.config.mjs",
    "eslint.config.cjs",
    "eslint.config.ts",
];
pub const UNSUPPORTED_CONFIG_MODE: &str = "uses a configuration mode pristine does not statically support";
pub const UNSUPPORTED_CONFIG_LOCATION: &str = "uses a configuration location pristine does not statically support";
pub const STRICT_PRESET: &str = "@typescript-eslint/strict-type-checked";
pub const REACT_HOOKS_PRESET: &str = "plugin:react-hooks/recommended";
pub const JSX_A11Y_PRESET: &str = "plugin:jsx-a11y/recommended";

const STRICT_TS_NAMES: &[&str] = &[
    "strictTypeChecked",
    "strictTypeCheckedOnly",
    "recommendedTypeChecked",
    "recommendedTypeCheckedOnly",
    "strict-type-checked",
    "recommended-type-checked",
];
const BENIGN_TS_NAMES: &[&str] = &[
    "recommended",
    "strict",
    "stylistic",
    "stylisticTypeChecked",
    "stylisticTypeCheckedOnly",
    "base",
    "eslintRecommended",
];
const REACT_HOOKS_PATHS: &[&[&str]] = &[
    &["configs", "recommended"],
    &["configs", "recommended-latest"],
    &["configs", "flat", "recommended"],
    &["configs", "flat", "recommended-latest"],
    &["configs", "flat/recommended"],
    &["configs", "flat/recommended-latest"],
    &["flatConfigs", "recommended"],
    &["flatConfigs", "recommended-latest"],
];
const JSX_A11Y_PATHS: &[&[&str]] = &[
    &["flatConfigs", "recommended"],
    &["flatConfigs", "strict"],
    &["configs", "recommended"],
    &["configs", "strict"],
];
const BENIGN_OTHER_PATHS: &[(&str, &[&str])] = &[
    ("js", &["configs", "recommended"]),
    ("js", &["configs", "all"]),
    ("react-refresh", &["configs", "vite"]),
    ("react-refresh", &["configs", "recommended"]),
    ("react-refresh", &["configs", "flat", "vite"]),
    ("react-refresh", &["configs", "flat", "recommended"]),
    ("prettier", &[]),
];

fn tail_matches(tail: &[String], candidate: &[&str]) -> bool {
    tail.len() == candidate.len() && tail.iter().zip(candidate).all(|(value, expected)| value == expected)
}

/// Classify a flat-config preset reference into a known preset or benign base.
pub fn classify_flat_preset(role: Option<&str>, tail: &[String]) -> (Option<&'static str>, bool) {
    let Some(role) = role else {
        return (None, false);
    };
    if role == "tseslint" && tail.len() == 2 && tail[0] == "configs" {
        return if STRICT_TS_NAMES.contains(&tail[1].as_str()) {
            (Some(STRICT_PRESET), true)
        } else {
            (None, BENIGN_TS_NAMES.contains(&tail[1].as_str()))
        };
    }
    if role == "tseslint-configs" && tail.len() == 1 {
        return if STRICT_TS_NAMES.contains(&tail[0].as_str()) {
            (Some(STRICT_PRESET), true)
        } else {
            (None, BENIGN_TS_NAMES.contains(&tail[0].as_str()))
        };
    }
    if role == "react-hooks" && REACT_HOOKS_PATHS.iter().any(|path| tail_matches(tail, path)) {
        return (Some(REACT_HOOKS_PRESET), true);
    }
    if role == "jsx-a11y" && JSX_A11Y_PATHS.iter().any(|path| tail_matches(tail, path)) {
        return (Some(JSX_A11Y_PRESET), true);
    }
    let benign = BENIGN_OTHER_PATHS
        .iter()
        .any(|(name, path)| *name == role && tail_matches(tail, path));
    (None, benign)
}

/// First flat-config file present at the repository root.
pub fn flat_config_path(project: &Project) -> Option<String> {
    for name in SUPPORTED_FLAT_CONFIGS {
        if project.entries.contains(*name) {
            return Some((*name).to_string());
        }
    }
    project
        .entries
        .iter()
        .find(|entry| entry.starts_with("eslint.config."))
        .cloned()
}

/// Resolve the ESLint configuration path and any static-verification limitation.
pub fn resolve_config(project: &Project, manifests: &[Manifest]) -> (String, Option<&'static str>) {
    if let Some(flat_path) = flat_config_path(project) {
        let limitation = if SUPPORTED_FLAT_CONFIGS.contains(&flat_path.as_str()) {
            None
        } else {
            Some(UNSUPPORTED_CONFIG_MODE)
        };
        return (flat_path, limitation);
    }
    if project.entries.contains(SUPPORTED_CONFIG) {
        return (SUPPORTED_CONFIG.to_string(), None);
    }
    let root_configs: Vec<&String> = project
        .entries
        .iter()
        .filter(|entry| entry.starts_with(".eslintrc"))
        .collect();
    if let Some(first) = root_configs.first() {
        return ((*first).clone(), Some(UNSUPPORTED_CONFIG_MODE));
    }
    if let Some(nested) = manifests
        .iter()
        .find(|manifest| manifest.path != PACKAGE_CONFIG && manifest.settings.contains_key(PACKAGE_CONFIG_KEY))
    {
        return (nested.path.clone(), Some(UNSUPPORTED_CONFIG_LOCATION));
    }
    (PACKAGE_CONFIG.to_string(), None)
}

/// `eslintConfig` table of the root package manifest.
pub fn package_config(manifest: Option<&Manifest>) -> Result<Map<String, Value>, UnverifiedConfigError> {
    let Some(manifest) = manifest else {
        return Err(UnverifiedConfigError::new(
            PACKAGE_CONFIG,
            format!("{PACKAGE_CONFIG} is unreadable"),
        ));
    };
    Ok(table(&manifest.settings, PACKAGE_CONFIG_KEY))
}
