//! Frontend boundary checks: React/TypeScript structure and safety rules.
//!
//! Ports `checks/boundaries/frontend/` (STR-16, STR-17, STR-18, SAFE-20,
//! SAFE-21, SAFE-22, SAFE-25, SAFE-26).

pub mod banned_use_effect;
pub mod common;
pub mod component_complexity;
pub mod hooks_rules;
pub mod index_keys;
pub mod jsx_accessibility;
pub mod tailwind_tokens;
pub mod vite_tailwind;
pub mod zod_type_drift;

use crate::checks::definitions::FileCheck;

pub const FILE_CHECKS: &[FileCheck] = &[
    zod_type_drift::CHECK,
    tailwind_tokens::CHECK,
    component_complexity::CHECK,
    banned_use_effect::CHECK,
    index_keys::CHECK,
    jsx_accessibility::CHECK,
    hooks_rules::CHECK,
    vite_tailwind::CHECK,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_expected_file_check_metadata() {
        let ids: Vec<_> = FILE_CHECKS.iter().map(|check| check.check_id).collect();
        assert_eq!(
            ids,
            [
                "STR-16", "STR-17", "STR-18", "SAFE-20", "SAFE-21", "SAFE-22", "SAFE-25", "SAFE-26"
            ]
        );
        assert!(
            FILE_CHECKS
                .iter()
                .all(|check| check.languages == crate::checks::definitions::CheckLanguages::ScriptOnly)
        );
        assert!(
            FILE_CHECKS
                .iter()
                .all(|check| !check.title.is_empty() && !check.summary.is_empty())
        );
    }
}
