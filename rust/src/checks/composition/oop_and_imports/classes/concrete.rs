use super::concrete_python::python_overrides;
use super::concrete_script::script_overrides;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

pub const CHECK: FileCheck = FileCheck {
    check_id: "DEP-1",
    title: "Concrete Inheritance Overrides",
    summary: concat!(
        "Python classes outside tests whose only base is a plain concrete class of the same module, one with no bases, decorators, abstract or stub methods, extension name, or other subclass there, and that override one of its methods that holds at least two statements. ",
        "JS/TS: the same single-variant override heuristic for plain same-module classes."
    ),
    languages: CheckLanguages::All,
    run: check_concrete_inheritance,
};

pub fn check_concrete_inheritance(parsed: &ParsedFile) -> Vec<Finding> {
    match parsed.language {
        _ if parsed.is_test => Vec::new(),
        Language::Python if parsed.text.contains("class ") => python_overrides(parsed),
        language if language.is_script() && parsed.text.contains("extends") => script_overrides(parsed),
        _ => Vec::new(),
    }
}
