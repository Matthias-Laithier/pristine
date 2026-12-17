//! Static strictness probes and lint configuration checks.

pub mod annotations;
pub mod ini;
pub mod jsonc;
pub mod linting;
pub mod python_strictness;
#[allow(clippy::module_inception)]
pub mod strictness;
pub mod typescript_strictness;
