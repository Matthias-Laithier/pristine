use std::sync::LazyLock;

use rustc_hash::FxHashSet;

pub const PYTHON_MODEL_CLIENTS: &[&str] = &[
    "openai",
    "anthropic",
    "mistralai.Mistral",
    "mistralai.client.Mistral",
    "google.generativeai",
    "cohere",
];

pub const SCRIPT_MODEL_CLIENTS: &[&str] = &["openai", "@anthropic-ai/sdk", "@mistralai/mistralai"];

const PYTHON_LIBRARY_CLIENTS: &[&str] = &[
    "requests",
    "httpx",
    "aiohttp",
    "boto3",
    "botocore",
    "aioboto3",
    "aiobotocore",
    "google.cloud",
    "azure",
    "psycopg",
    "psycopg2",
    "asyncpg",
    "pymongo",
    "motor",
    "redis",
    "kafka",
    "aiokafka",
    "confluent_kafka",
    "pika",
    "aio_pika",
    "stripe",
    "slack_sdk",
    "smtplib",
    "urllib.request.urlopen",
    "urllib.request.urlretrieve",
    "urllib.request.build_opener",
    "urllib.request.Request",
    "ftplib",
    "imaplib",
    "paramiko",
    "elasticsearch",
    "temporalio.client",
    "sqlalchemy.create_engine",
    "sqlalchemy.ext.asyncio.create_async_engine",
];

const SCRIPT_LIBRARY_CLIENTS: &[&str] = &[
    "axios",
    "node-fetch",
    "undici",
    "@aws-sdk",
    "@azure",
    "@google-cloud",
    "pg",
    "mysql2",
    "mongodb",
    "mongoose",
    "ioredis",
    "redis",
    "kafkajs",
    "amqplib",
    "stripe",
    "@slack/web-api",
    "nodemailer",
];

pub static PYTHON_CLIENTS: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| combined(PYTHON_LIBRARY_CLIENTS, PYTHON_MODEL_CLIENTS));

pub static SCRIPT_CLIENTS: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| combined(SCRIPT_LIBRARY_CLIENTS, SCRIPT_MODEL_CLIENTS));

pub static PYTHON_ENTRY_POINTS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    [
        "httpx.Client",
        "httpx.AsyncClient",
        "requests.Session",
        "requests.sessions.Session",
        "mistralai.Mistral",
        "mistralai.client.Mistral",
        "openai.OpenAI",
        "openai.AsyncOpenAI",
        "anthropic.Anthropic",
        "anthropic.AsyncAnthropic",
        "boto3.Session",
        "boto3.session.Session",
        "botocore.client.BaseClient",
        "boto3.resources.base.ServiceResource",
        "redis.Redis",
        "redis.asyncio.Redis",
        "asyncpg.Pool",
        "asyncpg.pool.Pool",
        "asyncpg.Connection",
        "asyncpg.connection.Connection",
        "aiohttp.ClientSession",
    ]
    .into_iter()
    .collect()
});

pub static SCRIPT_ENTRY_POINTS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    [
        "axios/AxiosInstance",
        "@mistralai/mistralai/Mistral",
        "openai/default",
        "openai/OpenAI",
        "@anthropic-ai/sdk/default",
        "@anthropic-ai/sdk/Anthropic",
        "@aws-sdk/client-s3/S3Client",
        "@aws-sdk/client-dynamodb/DynamoDBClient",
        "@aws-sdk/lib-dynamodb/DynamoDBDocumentClient",
        "ioredis/default",
        "ioredis/Redis",
        "redis/RedisClientType",
        "pg/Pool",
        "pg/PoolClient",
        "pg/Client",
        "undici/Client",
        "undici/Pool",
    ]
    .into_iter()
    .collect()
});

pub fn python_client_set() -> &'static FxHashSet<String> {
    static SET: LazyLock<FxHashSet<String>> = LazyLock::new(|| owned_set(&PYTHON_CLIENTS));
    &SET
}

pub fn python_model_client_set() -> &'static FxHashSet<String> {
    static SET: LazyLock<FxHashSet<String>> = LazyLock::new(|| owned_set(PYTHON_MODEL_CLIENTS));
    &SET
}

pub fn script_client_set() -> &'static FxHashSet<String> {
    static SET: LazyLock<FxHashSet<String>> = LazyLock::new(|| owned_set(&SCRIPT_CLIENTS));
    &SET
}

pub fn script_model_client_set() -> &'static FxHashSet<String> {
    static SET: LazyLock<FxHashSet<String>> = LazyLock::new(|| owned_set(SCRIPT_MODEL_CLIENTS));
    &SET
}

pub fn python_entry_prefixes() -> &'static FxHashSet<String> {
    static SET: LazyLock<FxHashSet<String>> = LazyLock::new(|| entry_prefixes(&PYTHON_ENTRY_POINTS, '.'));
    &SET
}

pub fn script_entry_prefixes() -> &'static FxHashSet<String> {
    static SET: LazyLock<FxHashSet<String>> = LazyLock::new(|| entry_prefixes(&SCRIPT_ENTRY_POINTS, '/'));
    &SET
}

fn combined(clients: &[&'static str], models: &[&'static str]) -> Vec<&'static str> {
    clients.iter().chain(models).copied().collect()
}

fn owned_set(names: &[&str]) -> FxHashSet<String> {
    names.iter().map(|name| (*name).to_string()).collect()
}

fn entry_prefixes(entries: &FxHashSet<&'static str>, separator: char) -> FxHashSet<String> {
    entries.iter().flat_map(|entry| prefixes_of(entry, separator)).collect()
}

fn prefixes_of(entry: &str, separator: char) -> impl Iterator<Item = String> + '_ {
    std::iter::once(entry.len())
        .chain(entry.match_indices(separator).map(|(index, _)| index))
        .map(move |end| entry[..end].to_string())
}

#[cfg(test)]
#[path = "libraries_tests.rs"]
mod tests;
