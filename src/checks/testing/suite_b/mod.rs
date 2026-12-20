pub(crate) mod rust_attributes;
pub(crate) mod script_scopes;
#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod tests {
    use crate::checks::definitions::CheckLanguages;
    use crate::checks::registry::{file_checks, path_checks};

    #[test]
    fn exports_the_five_checks_with_their_language_scope() {
        let expected_file = ["TEST-6", "TEST-7", "TEST-8", "TEST-10"];
        let files: Vec<_> = expected_file
            .iter()
            .map(|id| {
                *file_checks()
                    .iter()
                    .find(|check| check.check_id == *id)
                    .expect("registered file check")
            })
            .collect();
        assert_eq!(files[0].languages, CheckLanguages::All);
        assert_eq!(files[1].languages, CheckLanguages::All);
        assert_eq!(files[2].languages, CheckLanguages::ScriptOnly);
        assert_eq!(files[3].languages, CheckLanguages::All);

        let test_9 = *path_checks()
            .iter()
            .find(|check| check.check_id == "TEST-9")
            .expect("registered path check");
        assert_eq!(test_9.title, "Untested Production Modules");
    }
}
