use super::*;
use crate::checks::testing::suite_a::parse;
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
