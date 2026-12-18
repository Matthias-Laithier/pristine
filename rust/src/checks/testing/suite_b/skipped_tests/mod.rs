use crate::checks::testing::suite_b::rust_attributes::{TEST_ATTRIBUTES, attribute_name, attributes, has_attribute};
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

mod marks;
mod python;
mod script;
#[cfg(test)]
mod tests;

const SCRIPT_TOKENS: &[&str] = &[
    "skip",
    "runIf",
    "todo",
    "xit",
    "xtest",
    "xdescribe",
    "only",
    "fit",
    "fdescribe",
];

fn mentions_skip(parsed: &ParsedFile) -> bool {
    match parsed.language {
        Language::Python => parsed.text.contains("skip") || parsed.text.contains("xfail"),
        language if language.is_script() => SCRIPT_TOKENS.iter().any(|token| parsed.text.contains(token)),
        _ => false,
    }
}

fn rust_skipped(parsed: &ParsedFile) -> Vec<Finding> {
    if (!parsed.is_test && !parsed.text.contains("test")) || !parsed.text.contains("ignore") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["function_item"])
        .into_iter()
        .filter(|function| has_attribute(parsed, *function, TEST_ATTRIBUTES))
        .filter_map(|function| {
            attributes(function)
                .into_iter()
                .find(|attribute| attribute_name(parsed, *attribute) == "ignore")
        })
        .map(|attribute| {
            marks::error(
                parsed,
                attribute,
                format!("skipped test '{}'; {}", parsed.node_text(attribute), marks::SKIP_FIX),
            )
        })
        .collect()
}

pub(super) fn run(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language == Language::Rust {
        return rust_skipped(parsed);
    }
    if !parsed.is_test || !mentions_skip(parsed) {
        return Vec::new();
    }
    match parsed.language {
        Language::Python => python::skipped(parsed),
        language if language.is_script() => script::skipped(parsed),
        _ => Vec::new(),
    }
}
