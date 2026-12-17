//! Recognised client libraries and client entry points.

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

pub static PYTHON_CLIENTS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let mut clients: Vec<&'static str> = PYTHON_LIBRARY_CLIENTS.to_vec();
    clients.extend_from_slice(PYTHON_MODEL_CLIENTS);
    clients
});

pub static SCRIPT_CLIENTS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let mut clients: Vec<&'static str> = SCRIPT_LIBRARY_CLIENTS.to_vec();
    clients.extend_from_slice(SCRIPT_MODEL_CLIENTS);
    clients
});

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
    static SET: LazyLock<FxHashSet<String>> =
        LazyLock::new(|| PYTHON_CLIENTS.iter().map(|client| client.to_string()).collect());
    &SET
}

pub fn python_model_client_set() -> &'static FxHashSet<String> {
    static SET: LazyLock<FxHashSet<String>> =
        LazyLock::new(|| PYTHON_MODEL_CLIENTS.iter().map(|client| client.to_string()).collect());
    &SET
}

pub fn script_client_set() -> &'static FxHashSet<String> {
    static SET: LazyLock<FxHashSet<String>> =
        LazyLock::new(|| SCRIPT_CLIENTS.iter().map(|client| client.to_string()).collect());
    &SET
}

pub fn script_model_client_set() -> &'static FxHashSet<String> {
    static SET: LazyLock<FxHashSet<String>> =
        LazyLock::new(|| SCRIPT_MODEL_CLIENTS.iter().map(|client| client.to_string()).collect());
    &SET
}

pub fn python_entry_prefixes() -> &'static FxHashSet<String> {
    static SET: LazyLock<FxHashSet<String>> = LazyLock::new(|| {
        PYTHON_ENTRY_POINTS
            .iter()
            .flat_map(|entry| {
                let parts: Vec<&str> = entry.split('.').collect();
                (1..=parts.len()).map(move |end| parts[..end].join("."))
            })
            .collect()
    });
    &SET
}

pub fn script_entry_prefixes() -> &'static FxHashSet<String> {
    static SET: LazyLock<FxHashSet<String>> = LazyLock::new(|| {
        SCRIPT_ENTRY_POINTS
            .iter()
            .flat_map(|entry| {
                let parts: Vec<&str> = entry.split('/').collect();
                (1..=parts.len()).map(move |end| parts[..end].join("/"))
            })
            .collect()
    });
    &SET
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_sets_include_model_clients() {
        assert!(PYTHON_CLIENTS.contains(&"httpx"));
        assert!(PYTHON_CLIENTS.contains(&"openai"));
        assert!(SCRIPT_CLIENTS.contains(&"axios"));
        assert!(SCRIPT_CLIENTS.contains(&"openai"));
    }

    #[test]
    fn entry_points_build_dotted_prefixes() {
        let prefixes = python_entry_prefixes();
        assert!(prefixes.contains("httpx"));
        assert!(prefixes.contains("httpx.AsyncClient"));
        assert!(prefixes.contains("mistralai.client"));
        assert!(prefixes.contains("mistralai.client.Mistral"));
        let script = script_entry_prefixes();
        assert!(script.contains("axios"));
        assert!(script.contains("@aws-sdk/client-s3/S3Client"));
    }

    #[test]
    fn model_client_sets_are_subsets() {
        for client in PYTHON_MODEL_CLIENTS {
            assert!(python_client_set().contains(*client));
        }
        for client in SCRIPT_MODEL_CLIENTS {
            assert!(script_client_set().contains(*client));
        }
        assert!(python_model_client_set().contains("openai"));
    }
}
