mod lifecycle;
mod providers;
mod rust;
mod settings;

#[cfg(test)]
mod tests;

use crate::checks::boundaries::backend::common::RESOURCES_CHECK_ID;
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;

pub const CHECK: FileCheck = FileCheck {
    check_id: RESOURCES_CHECK_ID,
    anchor: FindingScope::Line,
    title: "Per-Request and Uncached Backend Resources",
    summary: concat!(
        "Flags heavyweight database/cache/HTTP/SDK client or BaseSettings construction inside loops or route handlers, ",
        "and uncached BaseSettings provider functions missing @lru_cache/@cache. Rust reqwest, redis, sqlx, diesel, r2d2/bb8/deadpool, ",
        "tokio_postgres, and mongodb pools/clients in loops or Axum/Actix handlers (attributes, extractors, or registered routes) are included; ",
        "lazy/once initializers, startup functions, Python tests/scripts/__main__.py, and Rust test scopes are exempt."
    ),
    languages: CheckLanguages::PythonAndRust,
    run: lifecycle::check_resource_lifecycle,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/resources.rs",
    "fn sync(urls: &[&str]) {\n    for url in urls {\n        let client = reqwest::Client::new();\n        let _ = (client, url);\n    }\n}\n",
));
