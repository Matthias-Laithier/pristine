macro_rules! string_list {
    ($($value:literal =>),* $(,)?) => {
        &[$($value),*]
    };
}

pub(crate) mod common;
pub(crate) mod singleton_facts;
#[cfg(test)]
pub(crate) mod test_support;

pub use singleton_facts::extract_singleton_facts_from_parsed;

#[cfg(test)]
mod tests {
    use crate::checks::registry::{file_checks, path_checks};

    #[test]
    fn exports_expected_check_metadata() {
        let dep11 = file_checks()
            .iter()
            .find(|check| check.check_id == "DEP-11")
            .expect("DEP-11 registered");
        assert!(dep11.summary.starts_with("Mega-barrel namespace imports"));

        let expected = [
            ("DEP-7", "Repository Architecture Contract"),
            ("DEP-8", "Public Facade and Private Internal Boundaries"),
            ("DEP-9", "Module Fan-Out and Unstable Hubs"),
            ("DEP-10", "Duplicate Singleton Resource Construction"),
        ];
        for (id, title) in expected {
            let check = path_checks()
                .iter()
                .find(|check| check.check_id == id)
                .unwrap_or_else(|| panic!("{id} registered"));
            assert_eq!(check.title, title, "{id}");
            if id == "DEP-10" {
                assert!(check.summary.starts_with("Detects heavyweight singleton resources"));
            }
        }
    }
}
