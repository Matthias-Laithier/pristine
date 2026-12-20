use super::CHECK as SERVICE_PLACEMENT;
use crate::checks::core::placement::common::test_support::parse;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::Language;

const RUST_CLIENT: &str = "use reqwest::Client;\n";
const RUST_LOCAL: &str = "use crate::services::http::Client;\nuse super::store::Store;\nuse std::sync::Arc;\n";
const TEST_MODULE: &str = "#[cfg(test)]\nmod tests {\n    use reqwest::Client;\n\n    #[test]\n    fn loads() {}\n}\n";
const TEST_ATTRIBUTE: &str = "#[cfg(test)]\nuse reqwest::Client;\n";
const SORTED: &str =
    "use std::sync::Arc;\nuse reqwest::Client;\nuse aws_sdk_s3::Client as S3Client;\n\npub fn load() {}\n";
const GROUPED: &str = "use sqlx::{postgres::PgPool, Row};\n\npub fn pool() -> PgPool {}\n";
const CLOUD: &str = "use google_cloud_storage::client::Client;\n\npub fn client() -> Client {}\n";

const SYNC: &str = "import os\nimport httpx\n\nCLIENT = httpx.AsyncClient()\n";
const FETCH: &str = "import json\nfrom urllib.request import urlopen\n\nurlopen(url)\n";
const PORT: &str =
    "import socket\nfrom urllib.request import getproxies\n\nwith socket.socket() as probe:\n    probe.bind(('', 0))\n";
const LLM: &str = "from mistralai.workflows import workflow\nfrom mistralai.client import Mistral\n\nMistral()\n";
const WORKFLOW: &str = "import mistralai.workflows as workflows\nfrom mistralai.client.models import OCRResponse\n\nworkflows.workflow.define()\nOCRResponse.model_validate(payload)\n";
const GEMINI: &str = "import cohere\nimport google.generativeai as genai\n\ncohere.Client()\n";
const CACHE: &str = "import redis\nfrom redis.exceptions import ConnectionError\n\ntry:\n    store()\nexcept (ConnectionError, redis.RedisError):\n    raise redis.RedisError('down')\n";
const SUMMARY: &str =
    "from openai import OpenAI\n\n\ndef summarize(client: OpenAI):\n    return client.chat.completions.create()\n";
const REGISTRY: &str = "from openai import OpenAI\n\n\ndef register(client: OpenAI):\n    return {'model': client}\n";
const FEED: &str = "import httpx\n\n\nclass OrderFeed:\n    def __init__(self, http: httpx.AsyncClient | None):\n        self.http = http\n\n    async def load(self):\n        return await self.http.get('/orders')\n";
const SUMMARIZER: &str = "from mistralai import Mistral\n\n\nclass Summarizer:\n    model: Mistral\n\n    def run(self):\n        return self.model.chat.complete(model='small')\n";
const CLIENT: &str = "import httpx\nCLIENT = httpx.AsyncClient()\n";
const RETRY: &str = "import httpx\nRETRYABLE = (httpx.TransportError, httpx.HTTPStatusError)\n";
const TYPE_CHECKING: &str = "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    import boto3\n";
const USED: &str = "import redis\nimport boto3\nimport redis.asyncio\n\nredis.asyncio.Redis()\nboto3.client('s3')\n";

const AXIOS: &str = "import { z } from \"zod\";\nimport axios from \"axios\";\naxios.get(\"/orders\");\n";
const STORE: &str = "import type OpenAI from \"openai\";\nimport * as pg from \"pg\";\n\nexport class OrderStore {\n  constructor(private readonly pool: pg.Pool) {}\n  load() { return this.pool.query(\"select 1\"); }\n}\nexport const ask = (client: OpenAI) => client.chat.completions.create({});\n";
const TYPES: &str = "import type { Stripe } from \"stripe\";\nimport { type ChatCompletion } from \"openai\";\n";
const ERRORS: &str = "import axios, { AxiosError } from \"axios\";\nif (error instanceof AxiosError) throw new AxiosError(\"failed\");\n";
const CARDS: &str = "import { CardSchema } from \"@mistralai/mistralai/models/components\";\nconst card = CardSchema.safeParse(value);\n";
const STORAGE: &str = "import { S3Client } from \"@aws-sdk/client-s3\";\nconst storage = new S3Client({});\n";
const ORDERS: &str = "export const orders = () => fetch(\"/api/orders\");\n";
const DB: &str = "const { Pool } = require(\"pg\");\nconst pool = new Pool();\n";
const KEEP: &str =
    "import type { AxiosInstance } from \"axios\";\nexport const keep = (http: AxiosInstance) => [http];\n";

type Expected = Option<usize>;

const RUST_CASES: &[(&str, &str, Expected)] = &[
    ("orders/services/sync.rs", RUST_CLIENT, None),
    ("orders/main.rs", RUST_CLIENT, None),
    ("src/lib.rs", "use sqlx::PgPool;\n", None),
    ("orders/test_sync.rs", RUST_CLIENT, None),
    ("orders/sync.rs", RUST_LOCAL, None),
    ("orders/sync.rs", "use serde::Serialize;\n\npub fn load() {}\n", None),
    ("orders/store.rs", TEST_MODULE, None),
    ("orders/store.rs", TEST_ATTRIBUTE, None),
    ("orders/sync.rs", SORTED, Some(2)),
    ("orders/store.rs", GROUPED, Some(1)),
    ("orders/storage.rs", CLOUD, Some(1)),
];
const PYTHON_CASES: &[(&str, &str, Expected)] = &[
    ("orders/sync.py", SYNC, Some(2)),
    ("orders/fetch.py", FETCH, Some(2)),
    ("orders/port.py", PORT, None),
    ("orders/llm.py", LLM, Some(2)),
    ("orders/workflow.py", WORKFLOW, None),
    ("orders/gemini.py", GEMINI, Some(1)),
    ("orders/cache.py", CACHE, None),
    ("orders/summary.py", SUMMARY, Some(4)),
    ("orders/registry.py", REGISTRY, None),
    ("orders/feed.py", FEED, Some(5)),
    ("orders/summarizer.py", SUMMARIZER, Some(5)),
    ("orders/services/sync.py", CLIENT, None),
    ("orders/main.py", CLIENT, None),
    ("orders/test_sync.py", CLIENT, None),
    ("orders/retry.py", RETRY, None),
    ("orders/store.py", TYPE_CHECKING, None),
];
const SCRIPT_CASES: &[(&str, &str, Language, Expected)] = &[
    ("web/api.ts", AXIOS, Language::TypeScript, Some(2)),
    ("web/store.ts", STORE, Language::TypeScript, Some(5)),
    ("web/billing.ts", TYPES, Language::TypeScript, None),
    ("web/errors.ts", ERRORS, Language::TypeScript, None),
    ("web/cards.ts", CARDS, Language::TypeScript, None),
    ("web/storage.ts", STORAGE, Language::TypeScript, Some(1)),
    ("web/orders.tsx", ORDERS, Language::Tsx, None),
    ("web/db.js", DB, Language::JavaScript, Some(1)),
    ("web/keep.ts", KEEP, Language::TypeScript, None),
];

fn run(path: &str, source: &str, language: Language) -> Vec<Finding> {
    (SERVICE_PLACEMENT.run)(&parse(path, source, language))
}

fn assert_cases(cases: &[(&str, &str, Expected)], language: Language) {
    for (path, source, expected) in cases {
        let findings = run(path, source, language);
        assert_eq!(findings.first().map(|finding| finding.line), *expected, "{path}");
        assert_eq!(findings.len(), usize::from(expected.is_some()), "{path}");
    }
}

#[test]
fn rust_and_python_fixtures_match_expected_lines_and_exemptions() {
    assert_cases(RUST_CASES, Language::Rust);
    assert_cases(PYTHON_CASES, Language::Python);
}

#[test]
fn script_fixtures_match_expected_lines_and_exemptions() {
    for (path, source, language, expected) in SCRIPT_CASES {
        let findings = run(path, source, *language);
        assert_eq!(findings.first().map(|finding| finding.line), *expected, "{path}");
        assert_eq!(findings.len(), usize::from(expected.is_some()), "{path}");
    }
}

#[test]
fn client_findings_list_sorted_libraries() {
    for (path, source, language, message) in [
        ("orders/sync.rs", SORTED, Language::Rust, "aws_sdk_s3, reqwest outside"),
        ("orders/cache.py", USED, Language::Python, "boto3, redis outside"),
    ] {
        let findings = run(path, source, language);
        assert_eq!(findings.len(), 1, "{path}");
        assert_eq!(findings[0].severity, Severity::Warning, "{path}");
        assert!(findings[0].message.contains(message), "{path}");
    }
}
