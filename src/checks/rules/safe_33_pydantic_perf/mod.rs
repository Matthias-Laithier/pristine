mod perf;
mod secrets;

#[cfg(test)]
mod tests;

use crate::checks::boundaries::backend::common::PYDANTIC_CHECK_ID;
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;

pub const CHECK: FileCheck = FileCheck {
    check_id: PYDANTIC_CHECK_ID,
    anchor: FindingScope::Line,
    title: "Pydantic v2 Hot-Path Performance and SecretStr",
    summary: "Function-scoped pydantic.TypeAdapter construction (exempt when given a function parameter), json/orjson double-serde round-trips with model_dump/model_validate, and plain str secret fields on BaseSettings. Tests are exempt.",
    languages: CheckLanguages::PythonOnly,
    run: perf::check_pydantic_perf,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;
