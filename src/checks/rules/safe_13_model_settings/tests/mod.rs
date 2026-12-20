mod bindings;
mod python;
mod script;

use super::run;
use crate::checks::core::values::test_support::{expect, parsed};
use crate::reports::findings::Severity;

pub(super) fn expect_model(path: &str, source: &str, expected: &[usize], context: &str) {
    expect(run, path, source, expected, Severity::Warning, context);
}
