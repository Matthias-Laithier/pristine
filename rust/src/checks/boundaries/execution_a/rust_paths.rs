use crate::syntax::ParsedFile;

const SUPPORT_DIRECTORIES: &[&str] = &["benches", "examples", "test_helpers"];

fn file_name(parsed: &ParsedFile) -> Option<&str> {
    parsed.pure_path().file_name()?.to_str()
}

pub fn is_cargo_support(parsed: &ParsedFile) -> bool {
    file_name(parsed) == Some("testutil.rs")
        || parsed
            .pure_path()
            .components()
            .filter_map(|component| component.as_os_str().to_str())
            .any(|name| SUPPORT_DIRECTORIES.contains(&name))
}

pub fn is_build_script(parsed: &ParsedFile) -> bool {
    file_name(parsed) == Some("build.rs")
}
