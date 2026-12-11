from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-7"
SOURCE = """import asyncio
import time as clock
from subprocess import run
import requests


async def refresh_rates(loop):
    clock.sleep(1)
    run(["git", "status"], timeout=5)
    requests.get(url, timeout=3)
    await asyncio.sleep(1)
    await asyncio.to_thread(run, ["git", "status"])
    await asyncio.to_thread(lambda: requests.get(url, timeout=3))
    await loop.run_in_executor(None, requests.get(url, timeout=3))

    def fetch_in_thread():
        return requests.get(url, timeout=3)

    return [lambda: clock.sleep(1), fetch_in_thread]


def refresh_rates_in_thread():
    clock.sleep(1)
    requests.get(url, timeout=3)
"""


def test_blocking_calls_in_async_functions_are_errors(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"rates.py": SOURCE})
    assert rule_findings(report, CHECK_ID) == [(8, "error"), (9, "error"), (10, "error")]


def test_unimported_names_are_not_resolved(run_pristine: RunPristine) -> None:
    source = "async def refresh_rates(requests):\n    requests.get(url)\n    sleep(1)\n"
    _, report = run_pristine({"rates.py": source})
    assert rule_findings(report, CHECK_ID) == []


def test_flags_sync_httpx_inside_async_def_and_allows_async_client(run_pristine: RunPristine) -> None:
    source = (
        "import httpx\n"
        "async def bad(url: str) -> object:\n"
        "    return httpx.get(url, timeout=5)\n"
        "async def good(url: str) -> object:\n"
        "    async with httpx.AsyncClient() as client:\n"
        "        return await client.get(url, timeout=5)\n"
    )
    _, report = run_pristine({"services/net.py": source})
    assert rule_findings(report, CHECK_ID) == [(3, "error")]


def test_flags_sync_ai_db_redis_cloud_sdks_inside_async_def(run_pristine: RunPristine) -> None:
    source = (
        "import asyncio\n"
        "import anthropic\n"
        "import boto3\n"
        "import openai\n"
        "import pymongo\n"
        "import qdrant_client\n"
        "import redis\n"
        "import sqlalchemy\n"
        "import sqlite3\n"
        "async def bad() -> None:\n"
        "    openai.OpenAI(timeout=5)\n"
        "    anthropic.Anthropic(timeout=5)\n"
        "    boto3.client('s3')\n"
        "    boto3.resource('dynamodb')\n"
        "    redis.Redis(socket_timeout=5)\n"
        "    redis.from_url('redis://localhost', socket_timeout=5)\n"
        "    pymongo.MongoClient()\n"
        "    sqlite3.connect(':memory:')\n"
        "    sqlalchemy.create_engine('sqlite://')\n"
        "    qdrant_client.QdrantClient()\n"
        "async def good() -> None:\n"
        "    openai.AsyncOpenAI(timeout=5)\n"
        "    anthropic.AsyncAnthropic(timeout=5)\n"
        "    await asyncio.to_thread(sqlite3.connect, ':memory:')\n"
    )
    _, report = run_pristine({"services/sdks.py": source})
    assert rule_findings(report, CHECK_ID) == [(line, "error") for line in range(11, 21)]


def test_script_generator_function_acts_as_sync_boundary_inside_async_function(run_pristine: RunPristine) -> None:
    source = (
        "import fs from 'node:fs';\n"
        "export async function outer() {\n"
        "  const syncGen = function* () {\n"
        "    yield fs.readFileSync('a.txt', 'utf8');\n"
        "  };\n"
        "  const asyncGen = async function* () {\n"
        "    yield fs.readFileSync('b.txt', 'utf8');\n"
        "  };\n"
        "  return [syncGen, asyncGen];\n"
        "}\n"
    )
    _, report = run_pristine({"services/gen.ts": source})
    assert rule_findings(report, CHECK_ID) == [(7, "error")]


def test_flags_thread_primitives_file_io_and_password_hashing_in_async_def(run_pristine: RunPristine) -> None:
    source = (
        "import asyncio\n"
        "import bcrypt\n"
        "import concurrent.futures\n"
        "import hashlib\n"
        "import queue\n"
        "import threading\n"
        "from pathlib import Path\n"
        "LOCK = threading.Lock()\n"
        "Q = queue.Queue()\n"
        "async def bad(fut: concurrent.futures.Future[int], p: Path) -> None:\n"
        "    LOCK.acquire()\n"
        "    Q.get()\n"
        "    Q.put(1)\n"
        "    fut.result()\n"
        "    open('a.txt')\n"
        "    p.read_text()\n"
        "    p.write_bytes(b'x')\n"
        "    bcrypt.hashpw(b'p', b's')\n"
        "    bcrypt.checkpw(b'p', b'h')\n"
        "    hashlib.pbkdf2_hmac('sha256', b'p', b's', 100)\n"
        "    hashlib.scrypt(b'p', salt=b's', n=16, r=8, p=1)\n"
        "async def good(p: Path) -> None:\n"
        "    Q.get(block=False)\n"
        "    await asyncio.to_thread(p.read_text)\n"
        "    await asyncio.to_thread(open, 'a.txt')\n"
    )
    _, report = run_pristine({"services/ops.py": source})
    assert rule_findings(report, CHECK_ID) == [(line, "error") for line in range(11, 22)]


def test_exempts_asyncio_primitives_and_test_file_io(run_pristine: RunPristine) -> None:
    source = (
        "import asyncio\n"
        "from pathlib import Path\n"
        "async def clean() -> None:\n"
        "    lock = asyncio.Lock()\n"
        "    q = asyncio.Queue()\n"
        "    await lock.acquire()\n"
        "    await q.get()\n"
    )
    _, report = run_pristine({"services/clean.py": source})
    assert rule_findings(report, CHECK_ID) == []
    test_io = (
        "from pathlib import Path\nasync def helper(p: Path) -> str:\n    open('a.txt')\n    return p.read_text()\n"
    )
    _, report2 = run_pristine({"tests/test_helper.py": test_io})
    assert rule_findings(report2, CHECK_ID) == []
