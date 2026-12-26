mod file_facts;
mod python_bindings;
mod python_calls;
#[cfg(test)]
pub(crate) mod python_collect;
#[cfg(not(test))]
mod python_collect;
mod rust_facts;
mod script_facts;
#[cfg(test)]
pub(crate) mod sites;
#[cfg(not(test))]
mod sites;

use crate::reports::outcomes::SingletonFacts;
use crate::syntax::{Language, ParsedFile};
use file_facts::is_eligible;
use python_calls::extract_parsed;
#[cfg(test)]
pub(crate) use rust_facts::extract_rust_singletons;
#[cfg(not(test))]
use rust_facts::extract_rust_singletons;
#[cfg(test)]
pub(crate) use script_facts::extract_script_singletons;
#[cfg(not(test))]
use script_facts::extract_script_singletons;
#[cfg(test)]
pub(crate) use sites::is_script_eligible;
#[cfg(not(test))]
use sites::is_script_eligible;

pub(crate) use file_facts::{Outcomes, is_skipped};
pub(crate) use rust_facts::is_rust_eligible;
pub(crate) use sites::{InputLanguages, SCRIPT_SUFFIXES, Sites, collect_sites};

fn script_facts(parsed: &ParsedFile) -> Option<SingletonFacts> {
    is_script_eligible(&parsed.path).then(|| extract_script_singletons(&parsed.text))
}

pub fn extract_singleton_facts_from_parsed(parsed: &ParsedFile) -> Option<SingletonFacts> {
    match parsed.language {
        Language::Python => is_eligible(&parsed.path).then(|| extract_parsed(parsed)),
        Language::Rust => (is_rust_eligible(&parsed.path) && !parsed.is_test).then(|| extract_rust_singletons(parsed)),
        language if language.is_script() => script_facts(parsed),
        _ => None,
    }
}
