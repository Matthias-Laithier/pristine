pub mod automation;
pub mod commands;
pub mod contract;
pub mod gates;
pub mod inspection;
pub mod installs;
pub mod layout;
pub mod lockfiles;
pub mod repository;
pub mod runtimes;
pub mod strict_mode;
pub mod strictness;
#[cfg(test)]
#[path = "tests/support.rs"]
pub(crate) mod tests_support;

pub use inspection::{CHECK_GROUPS, inspect_project};
