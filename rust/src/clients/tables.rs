//! Client import tables per language.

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
        for (index, character) in module.char_indices() {
            if character == self.separator {
                let prefix = &module[..index];
                if packages.contains(prefix) {
                    return Some(prefix.to_string());
                }
            }
        }
        None
    }
}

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
mod tests {
    use super::*;
    use crate::syntax::Language;

    fn parse(name: &str, text: &str, language: Language) -> ParsedFile {
        ParsedFile::parse(name.to_string(), language, text.to_string(), false).expect("parse")
    }

    #[test]
    fn python_table_matches_imports_and_injections() {
        let parsed = parse(
            "a.py",
            "import httpx\nhttpx.get('/x')\nasync def run(client: httpx.AsyncClient) -> None:\n    await client.get('/y')\n",
            Language::Python,
        );
        let clients = client_table("python").expect("table").clients(&parsed);
        assert!(
            clients
                .iter()
                .any(|client| client.client == "httpx" && client.line == 1)
        );
        assert!(
            clients
                .iter()
                .any(|client| client.client == "httpx" && client.line == 3)
        );
    }

    #[test]
    fn model_clients_are_limited_to_model_packages() {
        let parsed = parse(
            "a.py",
            "from openai import OpenAI\nfrom httpx import Client\nOpenAI()\nClient()\n",
            Language::Python,
        );
        let table = client_table("python").expect("table");
        let models: Vec<String> = table
            .model_clients(&parsed)
            .into_iter()
            .map(|client| client.client)
            .collect();
        assert_eq!(models, vec!["openai"]);
        let clients: Vec<String> = table.clients(&parsed).into_iter().map(|client| client.client).collect();
        assert!(clients.contains(&"openai".to_string()));
        assert!(clients.contains(&"httpx".to_string()));
    }

    #[test]
    fn script_table_matches_scoped_and_unscoped_packages() {
        let parsed = parse(
            "a.ts",
            "import { S3Client } from '@aws-sdk/client-s3';\nnew S3Client({});\nimport axios from 'axios';\naxios.get('/x');\n",
            Language::TypeScript,
        );
        let clients = client_table("typescript").expect("table").clients(&parsed);
        assert!(clients.iter().any(|client| client.client == "@aws-sdk"));
        assert!(clients.iter().any(|client| client.client == "axios"));
        assert!(client_table("tsx").is_some());
        assert!(client_table("javascript").is_some());
        assert!(client_table("rust").is_none());
    }

    #[test]
    fn package_of_prefers_exact_then_longest_separator_prefix() {
        let table = client_table("python").expect("table");
        let packages: FxHashSet<String> = ["mistralai".to_string(), "mistralai.Mistral".to_string()]
            .into_iter()
            .collect();
        assert_eq!(
            table.package_of("mistralai.Mistral", &packages).as_deref(),
            Some("mistralai.Mistral")
        );
        assert_eq!(
            table.package_of("mistralai.client.Mistral", &packages).as_deref(),
            Some("mistralai")
        );
        assert_eq!(table.package_of("unknown.thing", &packages), None);
    }

    #[test]
    fn library_names_are_sorted_and_unique() {
        let clients = vec![
            ClientImport {
                line: 1,
                client: "httpx".to_string(),
            },
            ClientImport {
                line: 2,
                client: "openai".to_string(),
            },
            ClientImport {
                line: 3,
                client: "httpx".to_string(),
            },
        ];
        assert_eq!(library_names(&clients), "httpx, openai");
    }
}
