use std::sync::LazyLock;

use rustc_hash::FxHashSet;

use crate::clients::injection::python::python_injected_clients;
use crate::clients::injection::script::script_injected_clients;
use crate::clients::libraries::{
    python_client_set, python_model_client_set, script_client_set, script_model_client_set,
};
use crate::clients::python_imports::python_import_targets;
use crate::clients::script_imports::script_import_modules;
use crate::syntax::ParsedFile;

pub const SCRIPT_LANGUAGES: &[&str] = &["javascript", "typescript", "tsx"];

static PYTHON_TABLE: LazyLock<ClientTable> = LazyLock::new(|| ClientTable {
    packages: python_client_set(),
    model_packages: python_model_client_set(),
    separator: '.',
    kind: ClientKind::Python,
});

static SCRIPT_TABLE: LazyLock<ClientTable> = LazyLock::new(|| ClientTable {
    packages: script_client_set(),
    model_packages: script_model_client_set(),
    separator: '/',
    kind: ClientKind::Script,
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientKind {
    Python,
    Script,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientImport {
    pub line: usize,
    pub client: String,
}

#[derive(Debug)]
pub struct ClientTable {
    pub packages: &'static FxHashSet<String>,
    pub model_packages: &'static FxHashSet<String>,
    pub separator: char,
    pub kind: ClientKind,
}

impl ClientTable {
    fn read_imports(&self, parsed: &ParsedFile, packages: &FxHashSet<String>) -> Vec<(String, usize)> {
        match self.kind {
            ClientKind::Python => python_import_targets(parsed, Some(packages)),
            ClientKind::Script => script_import_modules(parsed, Some(packages)),
        }
    }

    fn read_injected(&self, parsed: &ParsedFile) -> Vec<(String, usize)> {
        match self.kind {
            ClientKind::Python => python_injected_clients(parsed),
            ClientKind::Script => script_injected_clients(parsed),
        }
    }

    pub fn clients(&self, parsed: &ParsedFile) -> Vec<ClientImport> {
        let mut modules = self.read_imports(parsed, self.packages);
        modules.extend(self.read_injected(parsed));
        self.matches(modules, self.packages)
    }

    pub fn model_clients(&self, parsed: &ParsedFile) -> Vec<ClientImport> {
        let modules = self.read_imports(parsed, self.model_packages);
        self.matches(modules, self.model_packages)
    }

    pub fn matches(&self, modules: Vec<(String, usize)>, packages: &FxHashSet<String>) -> Vec<ClientImport> {
        modules
            .into_iter()
            .filter_map(|(module, line)| {
                self.package_of(&module, packages)
                    .map(|client| ClientImport { line, client })
            })
            .collect()
    }

    pub fn package_of(&self, module: &str, packages: &FxHashSet<String>) -> Option<String> {
        if packages.contains(module) {
            return Some(module.to_string());
        }
        module.match_indices(self.separator).find_map(|(index, _)| {
            let prefix = &module[..index];
            packages.contains(prefix).then(|| prefix.to_string())
        })
    }
}

pub fn client_table(language: &str) -> Option<&'static ClientTable> {
    match language {
        "python" => Some(&PYTHON_TABLE),
        "javascript" | "typescript" | "tsx" => Some(&SCRIPT_TABLE),
        _ => None,
    }
}

pub fn library_names(clients: &[ClientImport]) -> String {
    let mut names: Vec<&str> = clients.iter().map(|client| client.client.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    names.join(", ")
}

#[cfg(test)]
#[path = "tables_tests.rs"]
mod tests;
