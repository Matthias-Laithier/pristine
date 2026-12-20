use super::*;
use crate::checks::composition::architecture_a::extract_singleton_facts_from_parsed;
use crate::checks::composition::architecture_a::test_support::{
    TempRepo, expect_locations, fixtures, locations, run_path_check, write_tree,
};
use crate::reports::outcomes::Outcome;
use crate::syntax::{Language, ParsedFile};
const BOTO_DISTINCT_TREE: &[(&str, &str)] = fixtures![
    "app/storage.py" => "import boto3\ndef s3() -> object:\n    return boto3.client('s3')\n",
    "app/queue.py" => "import boto3\ndef sqs() -> object:\n    return boto3.client('sqs')\n",
];
const BOTO_DUP_TREE: &[(&str, &str)] = fixtures![
    "app/storage.py" => "import boto3\ndef s3() -> object:\n    return boto3.client('s3')\n",
    "app/uploads.py" => "from boto3 import client\ndef up() -> object:\n    return client(service_name='s3')\n",
];
pub(super) const SETTINGS_PROVIDER: &str = "from functools import lru_cache\nfrom pydantic_settings import BaseSettings\nclass AppSettings(BaseSettings):\n    env: str = 'dev'\n@lru_cache\ndef get_settings() -> AppSettings:\n    return AppSettings()\n";
const SETTINGS_DUP_TREE: &[(&str, &str)] = fixtures![
    "app/config.py" => SETTINGS_PROVIDER,
    "app/worker.py" => "from .config import AppSettings as Cfg\ndef run() -> str:\n    return Cfg().env\n",
];
const EXEMPT_SOURCE: &str = "from sqlalchemy import create_engine\ndef make() -> tuple[object, object]:\n    return create_engine('sqlite:///a'), create_engine('sqlite:///b')\n";
const EXEMPT_TREE: &[(&str, &str)] = fixtures![
    "app/db.py" => EXEMPT_SOURCE,
    "tests/test_db.py" => EXEMPT_SOURCE,
    "migrations/001_init.py" => EXEMPT_SOURCE,
    "alembic/env.py" => EXEMPT_SOURCE,
    "scripts/seed.py" => EXEMPT_SOURCE,
    "app/__main__.py" => EXEMPT_SOURCE,
];
pub(super) fn check<S: AsRef<str>, T: AsRef<str>>(label: &str, files: &[(S, T)]) -> Vec<Finding> {
    let repo = TempRepo::new(label);
    write_tree(repo.path(), files);
    let mut paths: Vec<String> = files.iter().map(|(path, _)| path.as_ref().to_string()).collect();
    paths.sort();
    run_path_check(repo.path(), &paths, CHECK.run)
}
pub(super) fn run_path_check_with_outcomes(
    root: &std::path::Path,
    paths: &[String],
    fill: impl FnOnce(&mut FxHashMap<String, Outcome>),
) -> Vec<Finding> {
    use crate::checks::composition::architecture_a::test_support::with_repo;
    with_repo(root, || {
        let mut outcomes = FxHashMap::default();
        fill(&mut outcomes);
        let context = PathCheckContext {
            files: paths,
            outcomes: &outcomes,
            graph_files: None,
        };
        check_singleton_resources(&context)
    })
}
pub(super) fn parsed(path: &str, language: Language, text: &str) -> ParsedFile {
    ParsedFile::parse(path.to_string(), language, text.to_string(), false).unwrap_or_else(|error| panic!("{error}"))
}
#[test]
fn extracts_singleton_facts_from_parsed_python_and_script() {
    let python = parsed(
        "app/db.py",
        Language::Python,
        "import httpx\ndef client() -> object:\n    return httpx.AsyncClient()\n",
    );
    let script = parsed(
        "src/db.ts",
        Language::TypeScript,
        "import { PrismaClient } from '@prisma/client';\nexport const db = new PrismaClient();\n",
    );
    let exempt = parsed(
        "tests/test_db.py",
        Language::Python,
        "import httpx\nhttpx.AsyncClient()\n",
    );
    assert_eq!(
        extract_singleton_facts_from_parsed(&python),
        Some(vec![(String::from("httpx.AsyncClient"), 3)])
    );
    assert_eq!(
        extract_singleton_facts_from_parsed(&script),
        Some(vec![(String::from("PrismaClient"), 2)])
    );
    assert_eq!(extract_singleton_facts_from_parsed(&exempt), None);
}
#[test]
fn flags_duplicate_db_cache_http_and_sdk_constructions_across_modules() {
    let mod_a = "from sqlalchemy import create_engine\nimport redis.asyncio as aioredis\nimport httpx\nfrom openai import AsyncOpenAI\ndef make() -> None:\n    create_engine('sqlite:///a')\n    aioredis.from_url('redis://a')\n    httpx.AsyncClient()\n    AsyncOpenAI()\n";
    let mod_b = "import sqlalchemy as sa\nfrom redis.asyncio import Redis\nfrom httpx import AsyncClient\nimport openai\ndef build() -> None:\n    sa.create_engine('sqlite:///b')\n    Redis.from_url('redis://b')\n    AsyncClient()\n    openai.AsyncOpenAI()\n";
    let findings = check("dep10-all", &[("app/db_a.py", mod_a), ("app/db_b.py", mod_b)]);
    assert_eq!(findings.len(), 8);
    assert!(
        findings
            .iter()
            .all(|finding| finding.check_id == CHECK_ID && finding.severity == Severity::Error)
    );
    let expected: FxHashSet<(String, usize)> = ["app/db_a.py", "app/db_b.py"]
        .iter()
        .flat_map(|path| (6..=9).map(move |line| ((*path).to_string(), line)))
        .collect();
    let actual: FxHashSet<(String, usize)> = locations(&findings).into_iter().collect();
    assert_eq!(actual, expected);
    assert!(
        findings
            .iter()
            .any(|finding| finding.message.contains("app/db_b.py") && finding.message.contains("lifespan"))
    );
}
#[test]
fn allows_distinct_boto3_services_and_exempt_paths() {
    for (label, files) in [
        ("dep10-boto-distinct", BOTO_DISTINCT_TREE),
        ("dep10-exempt", EXEMPT_TREE),
    ] {
        assert!(check(label, files).is_empty());
    }
}
#[test]
fn reports_duplicate_locations_and_messages() {
    let cases = [
        (
            check("dep10-boto-dup", BOTO_DUP_TREE),
            &[("app/storage.py", 3), ("app/uploads.py", 3)][..],
            &["boto3.client(\"s3\")"][..],
        ),
        (
            check("dep10-settings-dup", SETTINGS_DUP_TREE),
            &[("app/config.py", 7), ("app/worker.py", 3)][..],
            &["@lru_cache", "AppSettings"][..],
        ),
    ];
    for (findings, expected, messages) in cases {
        expect_locations(&findings, expected);
        assert!(
            findings
                .iter()
                .all(|finding| { messages.iter().all(|message| finding.message.contains(message)) })
        );
    }
}
