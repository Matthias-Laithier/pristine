use std::path::Path;

use crate::checks::core::placement::common::{base_name, finding, parent_parts};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::clients::tables::{client_table, library_names};
use crate::contract::{contract_relative, load_contract, matches_glob};
use crate::reports::findings::Finding;
use crate::reports::findings::Severity;
use crate::syntax::ParsedFile;

const CHECK_ID: &str = "STR-6";
const SERVICES_DIRECTORY: &str = "services";
const COMPOSITION_ROOT_NAMES: &[&str] = &[
    "main.py",
    "__main__.py",
    "app.py",
    "main.ts",
    "index.ts",
    "server.ts",
    "main.js",
    "index.js",
    "server.js",
];

fn matches_dir(path: &str, entry: &str, root_dir: Option<&str>) -> bool {
    let cleaned = entry.trim().trim_matches('/');
    if cleaned.is_empty() {
        return false;
    }
    if !cleaned.contains('/') && !cleaned.contains('*') {
        return parent_parts(path).contains(&cleaned);
    }
    matches_glob(&contract_relative(path, root_dir), cleaned)
}

pub(crate) fn is_in_service_dir(path: &str) -> bool {
    if parent_parts(path).contains(&SERVICES_DIRECTORY) {
        return true;
    }
    let Ok(contract) = load_contract(Some(Path::new(path))) else {
        return false;
    };
    contract
        .service_dirs
        .iter()
        .any(|entry| matches_dir(path, entry, contract.root_dir.as_deref()))
}

pub(crate) fn check_service_location(parsed: &ParsedFile) -> Vec<Finding> {
    let Some(table) = client_table(parsed.language.as_str()) else {
        return Vec::new();
    };
    let name = base_name(&parsed.path);
    if parsed.is_test || COMPOSITION_ROOT_NAMES.contains(&name) {
        return Vec::new();
    }
    if name.ends_with(".d.ts") || name.contains(".stories.") || parent_parts(&parsed.path).contains(&SERVICES_DIRECTORY)
    {
        return Vec::new();
    }
    let clients = table.clients(parsed);
    if clients.is_empty() || is_in_service_dir(&parsed.path) {
        return Vec::new();
    }
    let line = clients.iter().map(|client| client.line).min().unwrap_or(1);
    let message = format!(
        "imports external-system client library {} outside a services/ folder; wrap it in a service under services/ and build it in the composition root",
        library_names(&clients)
    );
    vec![finding(&parsed.path, line, CHECK_ID, Severity::Warning, message)]
}

pub(crate) const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Service Placement",
    summary: "Files importing an external-system client library (HTTP, cloud SDK, database, broker, LLM, mail) outside a services/ folder. Tests, composition roots, and type-only imports are exempt.",
    languages: CheckLanguages::All,
    run: check_service_location,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::core::placement::common::test_support::parse;
    use crate::syntax::Language;

    #[test]
    fn flags_used_python_clients_and_lists_libraries() {
        let parsed = parse(
            "orders/cache.py",
            "import redis\nimport boto3\nimport redis.asyncio\n\nredis.asyncio.Redis()\nboto3.client('s3')\n",
            Language::Python,
        );
        let findings = check_service_location(&parsed);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].line, 1);
        assert!(findings[0].message.contains("boto3, redis outside"));
    }

    #[test]
    fn exempts_services_tests_roots_errors_and_type_only_imports() {
        for (path, source) in [
            (
                "orders/services/sync.py",
                "import httpx\nCLIENT = httpx.AsyncClient()\n",
            ),
            ("orders/main.py", "import httpx\nCLIENT = httpx.AsyncClient()\n"),
            ("orders/test_sync.py", "import httpx\nCLIENT = httpx.AsyncClient()\n"),
            (
                "orders/retry.py",
                "import httpx\nRETRYABLE = (httpx.TransportError, httpx.HTTPStatusError)\n",
            ),
            (
                "orders/store.py",
                "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    import boto3\n",
            ),
        ] {
            assert!(
                check_service_location(&parse(path, source, Language::Python)).is_empty(),
                "{path}"
            );
        }
        let script = parse(
            "web/billing.ts",
            "import type { Stripe } from \"stripe\";\nimport { type ChatCompletion } from \"openai\";\n",
            Language::TypeScript,
        );
        assert!(check_service_location(&script).is_empty());
    }

    #[test]
    fn flags_script_clients_and_injected_clients() {
        let axios = parse(
            "web/api.ts",
            "import { z } from \"zod\";\nimport axios from \"axios\";\naxios.get(\"/orders\");\n",
            Language::TypeScript,
        );
        let findings = check_service_location(&axios);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].line, 2);

        let injected = parse(
            "web/store.ts",
            "import type OpenAI from \"openai\";\nimport * as pg from \"pg\";\n\nexport class OrderStore {\n  constructor(private readonly pool: pg.Pool) {}\n  load() { return this.pool.query(\"select 1\"); }\n}\nexport const ask = (client: OpenAI) => client.chat.completions.create({});\n",
            Language::TypeScript,
        );
        assert_eq!(check_service_location(&injected)[0].line, 5);
    }

    #[test]
    fn python_client_fixtures_match_expected_lines_and_exemptions() {
        let cases = [
            (
                "orders/sync.py",
                "import os\nimport httpx\n\nCLIENT = httpx.AsyncClient()\n",
                Some(2),
            ),
            (
                "orders/fetch.py",
                "import json\nfrom urllib.request import urlopen\n\nurlopen(url)\n",
                Some(2),
            ),
            (
                "orders/port.py",
                "import socket\nfrom urllib.request import getproxies\n\nwith socket.socket() as probe:\n    probe.bind(('', 0))\n",
                None,
            ),
            (
                "orders/llm.py",
                "from mistralai.workflows import workflow\nfrom mistralai.client import Mistral\n\nMistral()\n",
                Some(2),
            ),
            (
                "orders/workflow.py",
                "import mistralai.workflows as workflows\nfrom mistralai.client.models import OCRResponse\n\nworkflows.workflow.define()\nOCRResponse.model_validate(payload)\n",
                None,
            ),
            (
                "orders/gemini.py",
                "import cohere\nimport google.generativeai as genai\n\ncohere.Client()\n",
                Some(1),
            ),
            (
                "orders/cache.py",
                "import redis\nfrom redis.exceptions import ConnectionError\n\ntry:\n    store()\nexcept (ConnectionError, redis.RedisError):\n    raise redis.RedisError('down')\n",
                None,
            ),
            (
                "orders/summary.py",
                "from openai import OpenAI\n\n\ndef summarize(client: OpenAI):\n    return client.chat.completions.create()\n",
                Some(4),
            ),
            (
                "orders/registry.py",
                "from openai import OpenAI\n\n\ndef register(client: OpenAI):\n    return {'model': client}\n",
                None,
            ),
            (
                "orders/feed.py",
                "import httpx\n\n\nclass OrderFeed:\n    def __init__(self, http: httpx.AsyncClient | None):\n        self.http = http\n\n    async def load(self):\n        return await self.http.get('/orders')\n",
                Some(5),
            ),
            (
                "orders/summarizer.py",
                "from mistralai import Mistral\n\n\nclass Summarizer:\n    model: Mistral\n\n    def run(self):\n        return self.model.chat.complete(model='small')\n",
                Some(5),
            ),
        ];
        for (path, source, expected) in cases {
            let findings = check_service_location(&parse(path, source, Language::Python));
            assert_eq!(findings.first().map(|finding| finding.line), expected, "{path}");
            assert_eq!(findings.len(), usize::from(expected.is_some()), "{path}");
        }
    }

    #[test]
    fn script_client_fixtures_match_expected_lines_and_exemptions() {
        let cases = [
            (
                "web/errors.ts",
                "import axios, { AxiosError } from \"axios\";\nif (error instanceof AxiosError) throw new AxiosError(\"failed\");\n",
                None,
            ),
            (
                "web/cards.ts",
                "import { CardSchema } from \"@mistralai/mistralai/models/components\";\nconst card = CardSchema.safeParse(value);\n",
                None,
            ),
            (
                "web/storage.ts",
                "import { S3Client } from \"@aws-sdk/client-s3\";\nconst storage = new S3Client({});\n",
                Some(1),
            ),
            (
                "web/orders.tsx",
                "export const orders = () => fetch(\"/api/orders\");\n",
                None,
            ),
            (
                "web/db.js",
                "const { Pool } = require(\"pg\");\nconst pool = new Pool();\n",
                Some(1),
            ),
            (
                "web/keep.ts",
                "import type { AxiosInstance } from \"axios\";\nexport const keep = (http: AxiosInstance) => [http];\n",
                None,
            ),
        ];
        for (path, source, expected) in cases {
            let language = if path.ends_with(".js") {
                Language::JavaScript
            } else if path.ends_with(".tsx") {
                Language::Tsx
            } else {
                Language::TypeScript
            };
            let findings = check_service_location(&parse(path, source, language));
            assert_eq!(findings.first().map(|finding| finding.line), expected, "{path}");
            assert_eq!(findings.len(), usize::from(expected.is_some()), "{path}");
        }
    }
}
