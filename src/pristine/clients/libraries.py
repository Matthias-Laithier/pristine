PYTHON_MODEL_CLIENTS = (
    "openai",
    "anthropic",
    "mistralai.Mistral",
    "mistralai.client.Mistral",
    "google.generativeai",
    "cohere",
)
SCRIPT_MODEL_CLIENTS = ("openai", "@anthropic-ai/sdk", "@mistralai/mistralai")
PYTHON_CLIENTS = (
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
    *PYTHON_MODEL_CLIENTS,
)
SCRIPT_CLIENTS = (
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
    *SCRIPT_MODEL_CLIENTS,
)
PYTHON_ENTRY_POINTS = frozenset(
    {"httpx.Client", "httpx.AsyncClient", "requests.Session", "requests.sessions.Session"}
    | {"mistralai.Mistral", "mistralai.client.Mistral", "openai.OpenAI", "openai.AsyncOpenAI"}
    | {"anthropic.Anthropic", "anthropic.AsyncAnthropic", "boto3.Session", "boto3.session.Session"}
    | {"botocore.client.BaseClient", "boto3.resources.base.ServiceResource", "redis.Redis", "redis.asyncio.Redis"}
    | {"asyncpg.Pool", "asyncpg.pool.Pool", "asyncpg.Connection", "asyncpg.connection.Connection"}
    | {"aiohttp.ClientSession"}
)
SCRIPT_ENTRY_POINTS = frozenset(
    {"axios/AxiosInstance", "@mistralai/mistralai/Mistral", "openai/default", "openai/OpenAI"}
    | {"@anthropic-ai/sdk/default", "@anthropic-ai/sdk/Anthropic", "@aws-sdk/client-s3/S3Client"}
    | {"@aws-sdk/client-dynamodb/DynamoDBClient", "@aws-sdk/lib-dynamodb/DynamoDBDocumentClient"}
    | {"ioredis/default", "ioredis/Redis", "redis/RedisClientType", "pg/Pool", "pg/PoolClient", "pg/Client"}
    | {"undici/Client", "undici/Pool"}
)
