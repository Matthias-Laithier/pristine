mod async_blocking;
mod calls;
mod failures;
mod fanout;
mod operations;
mod rust_exemptions;

use crate::reports::findings::Finding;
use crate::syntax::Language;

fn findings(check_id: &str, path: &str, language: Language, source: &str) -> Vec<Finding> {
    let check = super::FILE_CHECKS
        .iter()
        .find(|check| check.check_id == check_id)
        .expect("registered check");
    (check.run)(&super::common::parse(path, language, source))
}

fn python(check_id: &str, path: &str, source: &str) -> Vec<Finding> {
    findings(check_id, path, Language::Python, source)
}

fn rust(check_id: &str, path: &str, source: &str) -> Vec<Finding> {
    findings(check_id, path, Language::Rust, source)
}

fn script(check_id: &str, stem: &str, extension: &str, source: &str) -> Vec<Finding> {
    let language = super::common::script_language(extension);
    findings(check_id, &format!("{stem}.{extension}"), language, source)
}

#[test]
fn exports_expected_file_check_metadata() {
    let ids: Vec<_> = super::FILE_CHECKS.iter().map(|check| check.check_id).collect();
    assert_eq!(
        ids,
        [
            "SAFE-3", "SAFE-4", "SAFE-5", "SAFE-7", "SAFE-8", "SAFE-17", "SAFE-18", "SAFE-19"
        ]
    );
}
