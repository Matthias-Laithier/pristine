pub mod discovery;
pub mod loading;
#[cfg(test)]
#[path = "tests/loading.rs"]
mod loading_tests;
pub mod makefile;
pub mod makefile_syntax;
#[cfg(test)]
#[path = "tests/makefile.rs"]
mod makefile_tests;
#[cfg(test)]
#[path = "tests/manifests.rs"]
mod manifest_tests;
pub mod manifests;
pub mod paths;
pub mod source {
    pub use crate::project::repository::manifests::SourceReader;
}
pub mod tools;
