//! TEST-5: live model clients in tests.
//!
//! Port of `pristine/checks/testing/model_clients_in_tests.py`.

use std::ffi::OsStr;
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::clients::libraries::{PYTHON_MODEL_CLIENTS, SCRIPT_MODEL_CLIENTS};
use crate::clients::literals::string_content;
use crate::clients::script_imports::{binding_targets, import_bindings as script_import_bindings, is_type_only_import};
use crate::clients::syntax::{import_bindings, qualified_callee};
use crate::clients::tables::{client_table, library_names};
use crate::files::path_roles::{PYTEST_CONFTEST, is_test_file};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::compact_text;
use crate::syntax::python_calls::keyword_values;
use crate::syntax::python_strings::is_constant_string;
use crate::syntax::{Language, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "TEST-5";
const PYTHON_ENV_READERS: &[&str] = &["os.getenv", "os.environ.get"];
const SCRIPT_ENVIRONMENTS: &[&str] = &["process.env", "import.meta.env"];
const IMPLICIT_ENV_PY_CLIENTS: &[&str] = &[
    "openai.OpenAI",
    "openai.AsyncOpenAI",
    "anthropic.Anthropic",
    "anthropic.AsyncAnthropic",
    "mistralai.Mistral",
    "mistralai.client.Mistral",
    "cohere.Client",
    "cohere.ClientV2",
    "cohere.AsyncClient",
];
const PY_LOCAL_CLIENT_KWS: &[&str] = &["base_url", "http_client", "server_url", "client", "async_client"];
const SCRIPT_LOCAL_CLIENT_KEYS: &[&str] = &["baseURL", "fetch", "serverURL", "httpClient"];

static MODEL_SURFACE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\.(chat|fim|embeddings|ocr|agents|conversations|classifiers|messages|responses|completions)\.\w+|\.generate_content\b")
        .expect("valid model surface regex")
});

fn is_within(module: &str, packages: &[&str], separator: char) -> bool {
    packages.iter().any(|package| {
        module == *package
            || (module.starts_with(package)
                && module
                    .get(package.len()..)
                    .is_some_and(|rest| rest.starts_with(separator)))
    })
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

fn all_environment_reads(reads: &[(bool, Option<String>)]) -> (bool, Option<String>) {
    if reads.is_empty() || !reads.iter().all(|(is_env, _)| *is_env) {
        return (false, None);
    }
    (true, reads.iter().find_map(|(_, key)| key.clone()))
}

fn python_key_name(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let node = node.filter(|node| is_constant_string(*node))?;
    Some(parsed.node_text(node).trim_matches(['\'', '"']).to_string())
}

fn read_python_key<'a>(
    parsed: &ParsedFile,
    value: Node<'a>,
    bindings: &FxHashMap<String, String>,
    assigned: &FxHashMap<String, Vec<Node<'a>>>,
) -> (bool, Option<String>) {
    if value.kind() == "identifier" {
        let reads: Vec<(bool, Option<String>)> = assigned
            .get(parsed.node_text(value))
            .map(|sources| {
                sources
                    .iter()
                    .filter(|source| source.kind() != "identifier")
                    .map(|source| read_python_key(parsed, *source, bindings, assigned))
                    .collect()
            })
            .unwrap_or_default();
        return all_environment_reads(&reads);
    }
    if value.kind() == "subscript" {
        let container = value.child_by_field_name("value");
        let is_read = container.is_some_and(|container| {
            qualified_callee(parsed.node_text(container), bindings).as_deref() == Some("os.environ")
        });
        return (is_read, python_key_name(parsed, value.child_by_field_name("subscript")));
    }
    if value.kind() != "call" {
        return (false, None);
    }
    let Some(arguments) = value.child_by_field_name("arguments") else {
        return (false, None);
    };
    let callee = callee_of(&parsed.text, value);
    let is_read =
        qualified_callee(&callee, bindings).is_some_and(|qualified| PYTHON_ENV_READERS.contains(&qualified.as_str()));
    (
        is_read,
        python_key_name(parsed, named_children(arguments).first().copied()),
    )
}

fn is_implicit_py_live_client(parsed: &ParsedFile, qualified: &str, arguments: Option<Node<'_>>) -> bool {
    if !IMPLICIT_ENV_PY_CLIENTS.contains(&qualified) {
        return false;
    }
    let arguments = arguments.map_or_else(Vec::new, named_children);
    if arguments.iter().any(|argument| argument.kind() != "keyword_argument") {
        return false;
    }
    let keywords = keyword_values(&parsed.text, &arguments);
    !keywords.contains_key("api_key") && !keywords.keys().any(|key| PY_LOCAL_CLIENT_KWS.contains(&key.as_str()))
}

fn python_live_clients(parsed: &ParsedFile) -> Option<(usize, Option<String>)> {
    let bindings = import_bindings(parsed);
    let mut assigned: FxHashMap<String, Vec<Node<'_>>> = FxHashMap::default();
    for node in parsed.nodes_of(&["assignment"]) {
        if let Some(value) = node.child_by_field_name("right") {
            let target = node
                .child_by_field_name("left")
                .map(|left| parsed.node_text(left).to_string())
                .unwrap_or_default();
            assigned.entry(target).or_default().push(value);
        }
    }
    for call in parsed.nodes_of(&["call"]) {
        let callee = callee_of(&parsed.text, call);
        let qualified = qualified_callee(&callee, &bindings).unwrap_or_default();
        if !is_within(&qualified, PYTHON_MODEL_CLIENTS, '.') {
            continue;
        }
        let arguments = call.child_by_field_name("arguments");
        let key = arguments
            .map(|arguments| keyword_values(&parsed.text, &named_children(arguments)))
            .and_then(|keywords| keywords.get("api_key").copied());
        if let Some(key) = key {
            let (is_environment, name) = read_python_key(parsed, key, &bindings, &assigned);
            if is_environment {
                return Some((line_of(call), name));
            }
        } else if is_implicit_py_live_client(parsed, &qualified, arguments) {
            return Some((line_of(call), None));
        }
    }
    None
}

fn script_api_key<'a>(parsed: &ParsedFile, call: Node<'a>) -> Option<Node<'a>> {
    let arguments = call.child_by_field_name("arguments")?;
    if arguments.named_child_count() == 0 {
        return None;
    }
    let options = arguments.named_child(0)?;
    if options.kind() != "object" {
        return None;
    }
    for entry in named_children(options) {
        if entry.kind() == "shorthand_property_identifier" && parsed.node_text(entry) == "apiKey" {
            return Some(entry);
        }
        if entry.kind() == "pair"
            && entry
                .child_by_field_name("key")
                .is_some_and(|key| parsed.node_text(key) == "apiKey")
        {
            return entry.child_by_field_name("value");
        }
    }
    None
}

fn is_implicit_script_live_client(parsed: &ParsedFile, call: Node<'_>) -> bool {
    if call.kind() != "new_expression" {
        return false;
    }
    let arguments = call.child_by_field_name("arguments");
    let options = arguments.and_then(|arguments| {
        (arguments.named_child_count() > 0)
            .then(|| arguments.named_child(0))
            .flatten()
    });
    let Some(options) = options else {
        return true;
    };
    if options.kind() != "object" {
        return false;
    }
    let entries = named_children(options);
    if entries.iter().any(|entry| entry.kind() == "spread_element") {
        return false;
    }
    let mut keys = Vec::new();
    for entry in entries {
        if entry.kind() == "shorthand_property_identifier" {
            keys.push(parsed.node_text(entry));
        } else if entry.kind() == "pair"
            && let Some(key) = entry.child_by_field_name("key")
        {
            keys.push(parsed.node_text(key));
        }
    }
    !keys.contains(&"apiKey") && !keys.iter().any(|key| SCRIPT_LOCAL_CLIENT_KEYS.contains(key))
}

fn script_env_key<'a>(
    parsed: &ParsedFile,
    value: Node<'a>,
    declared: &FxHashMap<String, Vec<Node<'a>>>,
) -> (bool, Option<String>) {
    if matches!(value.kind(), "identifier" | "shorthand_property_identifier") {
        let empty: FxHashMap<String, Vec<Node<'_>>> = FxHashMap::default();
        let reads: Vec<(bool, Option<String>)> = declared
            .get(parsed.node_text(value))
            .map(|sources| {
                sources
                    .iter()
                    .map(|source| script_env_key(parsed, *source, &empty))
                    .collect()
            })
            .unwrap_or_default();
        return all_environment_reads(&reads);
    }
    if !matches!(value.kind(), "member_expression" | "subscript_expression") {
        return (false, None);
    }
    let Some(container) = value.child_by_field_name("object") else {
        return (false, None);
    };
    if !SCRIPT_ENVIRONMENTS.contains(&compact_text(&parsed.text, Some(container)).as_ref()) {
        return (false, None);
    }
    let key = value
        .child_by_field_name("property")
        .or_else(|| value.child_by_field_name("index"));
    let name = key
        .map(|key| parsed.node_text(key).trim_matches(['"', '\'', '`']))
        .unwrap_or("");
    (true, (!name.is_empty()).then(|| name.to_string()))
}

fn script_live_clients(parsed: &ParsedFile) -> Option<(usize, Option<String>)> {
    let mut clients: FxHashSet<String> = FxHashSet::default();
    for statement in parsed.nodes_of(&["import_statement"]) {
        if is_type_only_import(statement) {
            continue;
        }
        let Some(source) = string_content(parsed, statement.child_by_field_name("source")) else {
            continue;
        };
        if !is_within(&source, SCRIPT_MODEL_CLIENTS, '/') {
            continue;
        }
        for binding in script_import_bindings(statement) {
            for (local, _) in binding_targets(parsed, binding, "", false) {
                clients.insert(local);
            }
        }
    }
    if clients.is_empty() {
        return None;
    }
    let mut declared: FxHashMap<String, Vec<Node<'_>>> = FxHashMap::default();
    for declarator in parsed.nodes_of(&["variable_declarator"]) {
        if let Some(value) = declarator.child_by_field_name("value") {
            let name = declarator
                .child_by_field_name("name")
                .map(|name| parsed.node_text(name).to_string())
                .unwrap_or_default();
            declared.entry(name).or_default().push(value);
        }
    }
    for call in parsed.nodes_of(&["new_expression", "call_expression"]) {
        let field = if call.kind() == "new_expression" {
            "constructor"
        } else {
            "function"
        };
        let callee = call
            .child_by_field_name(field)
            .map(|callee| parsed.node_text(callee))
            .unwrap_or("");
        if !clients.contains(callee.split('.').next().unwrap_or("")) {
            continue;
        }
        if let Some(key) = script_api_key(parsed, call) {
            let (is_environment, name) = script_env_key(parsed, key, &declared);
            if is_environment {
                return Some((line_of(call), name));
            }
        } else if is_implicit_script_live_client(parsed, call) {
            return Some((line_of(call), None));
        }
    }
    None
}

pub fn check_model_clients_in_tests(parsed: &ParsedFile) -> Vec<Finding> {
    let location = parsed.pure_path();
    let is_test = parsed.is_test
        && (is_test_file(location) || location.file_name() == Some(OsStr::new(PYTEST_CONFTEST)))
        && !location
            .components()
            .any(|component| component.as_os_str() == OsStr::new("evals"));
    let Some(table) = client_table(parsed.language.as_str()).filter(|_| is_test) else {
        return Vec::new();
    };
    if !mentions_clients(parsed) || !MODEL_SURFACE.is_match(&parsed.text) {
        return Vec::new();
    }
    let clients = table.model_clients(parsed);
    if clients.is_empty() {
        return Vec::new();
    }
    let first = if parsed.language == Language::Python {
        python_live_clients(parsed)
    } else {
        script_live_clients(parsed)
    };
    let Some((line, key)) = first else {
        return Vec::new();
    };
    let label = key.map_or_else(|| "an API key".to_string(), |key| format!("the {key} key"));
    vec![Finding::code(
        parsed.path.clone(),
        line,
        CHECK_ID,
        Severity::Warning,
        format!(
            "test calls a real model through {} with {label} from the environment; replace the model with a \
             fake that returns scripted outputs, and measure model quality with evals (make eval)",
            library_names(&clients)
        ),
    )]
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Live Model Clients in Tests",
    summary: "Test files constructing a real LLM SDK client (Python openai, anthropic, mistralai Mistral, google.generativeai, cohere; JS/TS openai, @anthropic-ai/sdk, @mistralai/mistralai) whose API key argument reads the environment, with a model API in use. Evals and type-only imports are exempt.",
    languages: CheckLanguages::All,
    run: check_model_clients_in_tests,
};

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    const PYTHON_SOURCE: &str = "import os\nfrom mistralai import Mistral\nimport openai\n\nlive_client = Mistral(api_key=os.environ[\"MISTRAL_API_KEY\"])\nlive_client.chat.complete(model=\"mistral-small-latest\", messages=messages)\n";
    const SCRIPT_SOURCE: &str = "import type { Mistral } from \"@mistralai/mistralai\";\nimport Anthropic from \"@anthropic-ai/sdk\";\nconst liveClient = new Anthropic({ apiKey: process.env.ANTHROPIC_API_KEY });\nawait liveClient.messages.create(request);\n";

    fn parse(path: &str, language: Language, source: &str) -> ParsedFile {
        ParsedFile::parse(
            path.to_string(),
            language,
            source.to_string(),
            crate::files::path_roles::is_test_path(Path::new(path)),
        )
        .expect("parse fixture")
    }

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
        let cases = [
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
        for (path, language, source) in cases {
            assert!(
                check_model_clients_in_tests(&parse(path, language, source)).is_empty(),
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
