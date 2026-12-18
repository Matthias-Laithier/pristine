pub mod biome;
pub mod cargo;
pub use self::eslint_flat::eslint_configurations;
pub mod eslint_flat {
    pub mod bindings;
    pub mod eslint_configurations;
    pub mod parser;
    pub mod tokens;
}
pub mod ruff;
pub mod shared;
pub mod typescript;

use crate::project::automation::{is_configured, is_typescript};
use crate::project::repository::loading::Project;
use crate::project::repository::tools::tool;

fn typescript_configured(project: &Project, name: &str) -> bool {
    let Some(tool) = tool(name) else {
        return false;
    };
    let Some(manifest) = project.root_manifest(tool.ecosystem) else {
        return false;
    };
    let entries: rustc_hash::FxHashSet<String> = project.entries.iter().cloned().collect();
    is_typescript(project, project.manifests(tool.ecosystem))
        && is_configured(tool, std::slice::from_ref(manifest), &entries)
}
