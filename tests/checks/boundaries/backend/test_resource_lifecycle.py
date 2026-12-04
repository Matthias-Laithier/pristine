from pristine.checks.boundaries.backend.resource_lifecycle import CHECK, CHECK_ID
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import parse_file


def _check(source: str, path: str = "app/api.py") -> list[Finding]:
    return CHECK.run(parse_file(path, source, "python"))


def test_flags_heavyweight_construction_inside_loops_and_stops_at_nested_scopes() -> None:
    source = (
        "import httpx\n"
        "from openai import OpenAI\n"
        "from pydantic_settings import BaseSettings\n"
        "class AppSettings(BaseSettings):\n"
        "    key: str = 'x'\n"
        "async def run(items: list[str]) -> None:\n"
        "    for item in items:\n"
        "        client = httpx.AsyncClient()\n"
        "        def deferred() -> object:\n"
        "            return httpx.AsyncClient()\n"
        "        factory = lambda: httpx.AsyncClient()\n"
        "    while items:\n"
        "        ai = OpenAI()\n"
        "        cfg = AppSettings()\n"
        "        break\n"
        "def lifespan() -> object:\n"
        "    return httpx.Client()\n"
    )
    findings = _check(source)
    assert [(f.line, f.check_id, f.severity) for f in findings] == [
        (8, CHECK_ID, Severity.ERROR),
        (13, CHECK_ID, Severity.ERROR),
        (14, CHECK_ID, Severity.ERROR),
    ]
    assert all("inside a loop" in finding.message for finding in findings)


def test_flags_heavyweight_construction_directly_in_fastapi_route_handlers() -> None:
    source = (
        "import boto3\n"
        "import redis.asyncio as aioredis\n"
        "from sqlalchemy import create_engine\n"
        "from pydantic_settings import BaseSettings\n"
        "class AppSettings(BaseSettings):\n"
        "    dsn: str = 'db'\n"
        "@app.get('/a')\n"
        "async def get_a() -> object:\n"
        "    return create_engine('postgresql://db')\n"
        "@router.post('/b')\n"
        "async def post_b() -> object:\n"
        "    return aioredis.from_url('redis://cache')\n"
        "@users_router.api_route('/c')\n"
        "def route_c() -> tuple[object, object]:\n"
        "    return boto3.client('s3'), AppSettings()\n"
        "@router.get('/ok')\n"
        "async def ok(client: object = Depends(get_client)) -> object:\n"
        "    return client\n"
    )
    findings = _check(source)
    assert [(f.line, f.severity) for f in findings] == [
        (9, Severity.ERROR),
        (12, Severity.ERROR),
        (15, Severity.ERROR),
        (15, Severity.ERROR),
    ]
    assert all("route handler" in finding.message and "Depends" in finding.message for finding in findings)


def test_flags_uncached_local_base_settings_provider_and_allows_cached_or_non_provider() -> None:
    source = (
        "import functools\nfrom functools import cache, lru_cache\nfrom pydantic_settings import BaseSettings\n"
        "class AppSettings(BaseSettings):\n    env: str = 'dev'\n"
        "def get_settings() -> AppSettings:\n    return AppSettings()\n"
        "def build_settings() -> AppSettings:\n    cfg = AppSettings()\n    return cfg\n"
        "@lru_cache\ndef cached_a() -> AppSettings:\n    return AppSettings()\n"
        "@functools.lru_cache(maxsize=1)\ndef cached_b() -> AppSettings:\n    return AppSettings()\n"
        "@cache\ndef cached_c() -> AppSettings:\n    return AppSettings()\n"
        "@functools.cache\ndef cached_d() -> AppSettings:\n    return AppSettings()\n"
        "def bootstrap() -> str:\n    settings = AppSettings()\n    return settings.env\n"
    )
    findings = _check(source, "app/config.py")
    assert [(f.line, f.severity) for f in findings] == [(6, Severity.ERROR), (8, Severity.ERROR)]
    assert all("@lru_cache" in finding.message and ".env" in finding.message for finding in findings)


def test_flags_imported_settings_provider_only_when_used_in_depends_or_route() -> None:
    with_depends = (
        "from fastapi import Depends\n"
        "from app.config import AppSettings\n"
        "def get_settings() -> AppSettings:\n"
        "    return AppSettings()\n"
        "@router.get('/health')\n"
        "def health(s: AppSettings = Depends(get_settings)) -> str:\n"
        "    return s.env\n"
    )
    depends_findings = _check(with_depends)
    assert [(f.line, f.severity) for f in depends_findings] == [(3, Severity.ERROR)]

    with_route_call = (
        "from .settings import AppSettings\n"
        "def load_settings() -> AppSettings:\n"
        "    return AppSettings()\n"
        "@app.get('/info')\n"
        "def info() -> str:\n"
        "    return load_settings().env\n"
    )
    route_findings = _check(with_route_call)
    assert [(f.line, f.severity) for f in route_findings] == [(2, Severity.ERROR)]

    standalone = "from app.config import AppSettings\ndef get_settings() -> AppSettings:\n    return AppSettings()\n"
    assert _check(standalone) == []


def test_exempts_tests_scripts_and_main() -> None:
    source = "import httpx\n@app.get('/x')\ndef x() -> object:\n    return httpx.AsyncClient()\n"
    assert _check(source, "tests/test_api.py") == []
    assert _check(source, "scripts/smoke.py") == []
    assert _check(source, "app/__main__.py") == []


def test_depends_keyword_zero_maxsize_lru_cache_and_default_arg_client() -> None:
    source = (
        "from functools import lru_cache\n"
        "import httpx\n"
        "from fastapi import Depends\n"
        "from app.config import AppSettings\n"
        "@lru_cache(maxsize=0)\n"
        "def get_settings() -> AppSettings:\n"
        "    return AppSettings()\n"
        "@router.get('/health')\n"
        "def health(s: AppSettings = Depends(dependency=get_settings), client=httpx.Client()) -> str:\n"
        "    return s.env\n"
    )
    findings = _check(source)
    assert [(f.line, f.severity) for f in findings] == [(6, Severity.ERROR)]
