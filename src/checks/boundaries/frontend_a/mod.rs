pub mod jsx_support;

pub use jsx_support as common;

#[cfg(test)]
mod tests {
    use crate::checks::definitions::CheckLanguages;
    use crate::checks::registry::file_checks;

    #[test]
    fn exports_expected_file_check_metadata() {
        let expected = [
            "STR-16", "STR-17", "STR-18", "SAFE-20", "SAFE-21", "SAFE-22", "SAFE-25", "SAFE-26",
        ];
        let checks: Vec<_> = expected
            .iter()
            .map(|id| {
                *file_checks()
                    .iter()
                    .find(|check| check.check_id == *id)
                    .expect("registered check")
            })
            .collect();
        assert_eq!(checks[0].languages, CheckLanguages::TypeScriptOnly);
        assert!(
            checks[1..]
                .iter()
                .all(|check| check.languages == CheckLanguages::ScriptOnly)
        );
        assert!(
            checks
                .iter()
                .all(|check| !check.title.is_empty() && !check.summary.is_empty())
        );
    }
}
