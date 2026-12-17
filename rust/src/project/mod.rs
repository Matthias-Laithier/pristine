//! Project-level checks: Makefile contract, gates, static analysis and dependencies.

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

pub use inspection::{CHECK_GROUPS, inspect_project};

#[cfg(test)]
pub(crate) mod tests_support;
