use super::*;
use crate::catalog::check_listing::check_entries;
use std::collections::BTreeSet;

#[test]
fn catalog_ids_are_unique_and_languages_are_selectable() {
    let mut ids = BTreeSet::new();
    let mut languages = BTreeSet::new();
    for entry in check_entries() {
        assert!(ids.insert(entry.check_id), "{}", entry.check_id);
        let names: BTreeSet<_> = entry.languages.iter().copied().collect();
        assert_eq!(names.len(), entry.languages.len());
        languages.extend(names);
    }
    for name in languages {
        assert_eq!(name, name.to_ascii_lowercase());
        assert!(Cli::try_parse_from(["pristine", "checks", "--language", name]).is_ok());
    }
    let error = Cli::try_parse_from(["pristine", "checks", "--language", "unknown"]).unwrap_err();
    assert_eq!(error.exit_code(), 2);
}

#[test]
fn threads_require_explicit_opt_in() {
    for flags in [vec![], vec!["--in-process"]] {
        let cli = Cli::try_parse_from(
            ["pristine", "check", ".", "--jobs", "2"]
                .into_iter()
                .chain(flags.iter().copied()),
        )
        .unwrap();
        let Commands::Check(args) = cli.command else {
            panic!("expected check")
        };
        assert_eq!(args.in_process, !flags.is_empty());
        assert_eq!(args.jobs, Some(2));
    }
}
