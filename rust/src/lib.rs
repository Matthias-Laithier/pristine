#![forbid(unsafe_code)]

#[cfg(test)]
pub static TEST_CWD_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub mod audit;
pub mod catalog;
pub mod checks;
pub mod cli;
pub mod clients;
pub mod contract;
pub mod engine;
pub mod files;
pub mod imports;
pub mod project;
pub mod reports;
pub mod services;
pub mod settings;
pub mod syntax;
