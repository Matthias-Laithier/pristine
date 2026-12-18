use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::clients::libraries::{PYTHON_MODEL_CLIENTS, SCRIPT_MODEL_CLIENTS};
use crate::clients::tables::{ClientImport, client_table, library_names};
use crate::files::path_roles::{PYTEST_CONFTEST, is_test_file};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};
use regex::Regex;
use rustc_hash::FxHashMap;
use std::{ffi::OsStr, sync::LazyLock};
use tree_sitter::Node;
mod python;
mod script;
const CHECK_ID: &str = "TEST-5";
static MODEL_SURFACE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"\.(chat|fim|embeddings|ocr|agents|conversations|classifiers|messages|responses|completions)\.\w+|\.generate_content\b")
        .ok()
});
pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Live Model Clients in Tests",
    summary: "Test files constructing a real LLM SDK client (Python openai, anthropic, mistralai Mistral, google.generativeai, cohere; JS/TS openai, \
@anthropic-ai/sdk, @mistralai/mistralai) whose API key argument reads the environment, with a model API in use. Evals and type-only imports are exempt.",
    languages: CheckLanguages::All,
    run: check_model_clients_in_tests,
};
pub(super) fn is_within(module: &str, packages: &[&str], separator: char) -> bool {
    packages.iter().any(|package| {
        module == *package
            || module
                .strip_prefix(package)
                .is_some_and(|rest| rest.starts_with(separator))
    })
}
pub(super) fn all_environment_reads(reads: &[(bool, Option<String>)]) -> (bool, Option<String>) {
    if reads.is_empty() || !reads.iter().all(|(is_env, _)| *is_env) {
        return (false, None);
    }
    (true, reads.iter().find_map(|(_, key)| key.clone()))
}
fn declared_values<'a>(
    parsed: &'a ParsedFile,
    kind: &str,
    name_field: &str,
    value_field: &str,
) -> FxHashMap<String, Vec<Node<'a>>> {
    let mut declared: FxHashMap<String, Vec<Node<'a>>> = FxHashMap::default();
    for node in parsed.nodes_of(&[kind]) {
        let (Some(name), Some(value)) = (
            node.child_by_field_name(name_field),
            node.child_by_field_name(value_field),
        ) else {
            continue;
        };
        declared
            .entry(parsed.node_text(name).to_string())
            .or_default()
            .push(value);
    }
    declared
}
fn in_scope(parsed: &ParsedFile) -> bool {
    let location = parsed.pure_path();
    let evals = location
        .components()
        .any(|component| component.as_os_str() == OsStr::new("evals"));
    parsed.is_test && !evals && (is_test_file(location) || location.file_name() == Some(OsStr::new(PYTEST_CONFTEST)))
}
fn live_client_finding(parsed: &ParsedFile, line: usize, key: Option<String>, clients: &[ClientImport]) -> Finding {
    let label = key.map_or_else(|| "an API key".to_string(), |key| format!("the {key} key"));
    let message = format!(
        "test calls a real model through {} with {label} from the environment; replace the model with a fake that returns scripted outputs, and measure model quality with evals (make eval)",
        library_names(clients)
    );
    Finding::code(parsed.path.clone(), line, CHECK_ID, Severity::Warning, message)
}
fn mentions_clients(parsed: &ParsedFile) -> bool {
    let (names, separator): (&[&str], char) = if parsed.language == Language::Python {
        (PYTHON_MODEL_CLIENTS, '.')
    } else {
        (SCRIPT_MODEL_CLIENTS, '/')
    };
    names
        .iter()
        .any(|name| parsed.text.contains(name.split(separator).next().unwrap_or("")))
}
pub fn check_model_clients_in_tests(parsed: &ParsedFile) -> Vec<Finding> {
    let Some(table) = client_table(parsed.language.as_str()).filter(|_| in_scope(parsed)) else {
        return Vec::new();
    };
    if !mentions_clients(parsed)
        || !MODEL_SURFACE
            .as_ref()
            .is_some_and(|surface| surface.is_match(&parsed.text))
    {
        return Vec::new();
    }
    let clients = table.model_clients(parsed);
    if clients.is_empty() {
        return Vec::new();
    }
    let live = if parsed.language == Language::Python {
        python::live_clients(parsed)
    } else {
        script::live_clients(parsed)
    };
    let Some((line, key)) = live else {
        return Vec::new();
    };
    vec![live_client_finding(parsed, line, key, &clients)]
}
#[cfg(test)]
mod tests {
    use super::super::parse;
    use super::*;
    const PYTHON_SOURCE: &str = "import os\nfrom mistralai import Mistral\nimport openai\n\nlive_client = Mistral(api_key=os.environ[\"MISTRAL_API_KEY\"])\nlive_client.chat.complete(model=\"mistral-small-latest\", messages=messages)\n";
    const SCRIPT_SOURCE: &str = "import type { Mistral } from \"@mistralai/mistralai\";\nimport Anthropic from \"@anthropic-ai/sdk\";\nconst liveClient = new Anthropic({ apiKey: process.env.ANTHROPIC_API_KEY });\nawait liveClient.messages.create(request);\n";
    const EXEMPT_CASES: &[(&str, Language, &str)] = &[
        ("evals/tests/test_summary.py", Language::Python, PYTHON_SOURCE),
        ("services/summary.py", Language::Python, PYTHON_SOURCE),
        (
            "tests/test_recorded.py",
            Language::Python,
            "from mistralai import Mistral\nclient = Mistral(api_key=\"recorded\")\nclient.chat.complete()\n",
        ),
        (
            "tests/test_files.py",
            Language::Python,
            "import os\nfrom mistralai import Mistral\nMistral(api_key=os.environ[\"MISTRAL_API_KEY\"]).files.list()\n",
        ),
        (
            "tests/test_offline.py",
            Language::Python,
            "import os\nimport openai\nos.environ[\"OPENAI_API_KEY\"] = \"offline\"\nopenai.chat.completions.create()\n",
        ),
        (
            "tests/test_errors.py",
            Language::Python,
            "import os\nfrom anthropic.types import Message\nos.getenv(\"ANTHROPIC_API_KEY\")\nclient.messages.create()\n",
        ),
        (
            "src/types.test.ts",
            Language::TypeScript,
            "import type { Mistral } from \"@mistralai/mistralai\";\nprocess.env.MISTRAL_API_KEY;\nclient.chat.complete();\n",
        ),
    ];
    fn python(address: &str, source: &str) -> Vec<Finding> {
        check_model_clients_in_tests(&parse(address, Language::Python, source))
    }
    fn script(address: &str, source: &str) -> Vec<Finding> {
        check_model_clients_in_tests(&parse(address, Language::TypeScript, source))
    }
    #[test]
    fn tests_calling_real_model_clients_are_warnings() {
        let py = python("tests/test_summary.py", PYTHON_SOURCE);
        assert_eq!(py.len(), 1);
        assert_eq!(py[0].line, 5);
        assert_eq!(py[0].severity, Severity::Warning);
        assert_eq!(
            py[0].message,
            "test calls a real model through mistralai.Mistral with the MISTRAL_API_KEY key from the environment; replace the model with a fake that returns scripted outputs, and measure model quality with evals (make eval)"
        );
        let ts = script("src/summary.test.ts", SCRIPT_SOURCE);
        assert_eq!(ts.len(), 1);
        assert_eq!(ts[0].line, 3);
        assert_eq!(
            ts[0].message,
            "test calls a real model through @anthropic-ai/sdk with the ANTHROPIC_API_KEY key from the environment; replace the model with a fake that returns scripted outputs, and measure model quality with evals (make eval)"
        );
    }
    #[test]
    fn the_key_is_traced_from_the_environment_into_the_client() {
        let traced = "from os import environ\nimport openai\n\ntoken = environ.get('LLM_TOKEN')\nopenai.OpenAI(api_key=token).chat.completions.create()\n";
        let implicit = "import openai\n\nopenai.OpenAI().chat.completions.create()\n";
        let local_fake = "import openai\n\nopenai.OpenAI(base_url='http://localhost:8000').chat.completions.create()\n";
        let traced = python("tests/test_traced.py", traced);
        assert_eq!(traced[0].line, 5);
        assert!(traced[0].message.contains("the LLM_TOKEN key"));
        let implicit = python("tests/test_implicit.py", implicit);
        assert_eq!(implicit[0].line, 3);
        assert!(implicit[0].message.contains("an API key"));
        assert!(python("tests/test_local.py", local_fake).is_empty());
    }
    #[test]
    fn evals_production_code_fakes_and_non_client_imports_are_exempt() {
        for (path, language, source) in EXEMPT_CASES {
            assert!(
                check_model_clients_in_tests(&parse(path, *language, source)).is_empty(),
                "{path}"
            );
        }
    }
    #[test]
    fn conftest_counts_and_test_support_files_are_exempt() {
        assert!(python("tests/recorded/record.py", PYTHON_SOURCE).is_empty());
        assert_eq!(python("tests/conftest.py", PYTHON_SOURCE).len(), 1);
    }
}
