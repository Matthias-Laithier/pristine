use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

mod common;
mod python;
mod python_evidence;
mod python_scope;
mod rust;
#[cfg(test)]
mod rust_tests;
mod script;
mod script_evidence;
#[cfg(test)]
mod tests;

pub(super) fn run(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language == Language::Rust {
        return rust::weak_tests(parsed);
    }
    if !parsed.is_test {
        return Vec::new();
    }
    match parsed.language {
        Language::Python => python::weak_tests(parsed),
        language if language.is_script() => script::weak_tests(parsed),
        _ => Vec::new(),
    }
}
