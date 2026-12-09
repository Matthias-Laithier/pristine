from pathlib import Path

import pytest

from pristine.checks.composition.architecture.singleton_resources.check import CHECK_ID, check_singleton_resources
from pristine.reports.findings import Finding, Severity
from tests.conftest import run_git


def _write_tree(tmp_path: Path, tree: dict[str, str]) -> list[str]:
    for name, source in tree.items():
        location = tmp_path / name
        location.parent.mkdir(parents=True, exist_ok=True)
        location.write_text(source, encoding="utf-8")
    return sorted(tree)


def _check_tree(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, tree: dict[str, str], only: list[str] | None = None
) -> list[Finding]:
    tmp_path.mkdir(parents=True, exist_ok=True)
    monkeypatch.chdir(tmp_path)
    paths = _write_tree(tmp_path, tree)
    return check_singleton_resources(paths if only is None else only)


def test_flags_duplicate_db_cache_http_and_sdk_constructions_across_modules(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    mod_a = (
        "from sqlalchemy import create_engine\nimport redis.asyncio as aioredis\nimport httpx\n"
        "from openai import AsyncOpenAI\ndef make() -> None:\n    create_engine('postgresql://a')\n"
        "    aioredis.from_url('redis://a')\n    httpx.AsyncClient()\n    AsyncOpenAI()\n"
    )
    mod_b = (
        "import sqlalchemy as sa\nfrom redis.asyncio import Redis\nfrom httpx import AsyncClient\nimport openai\n"
        "def build() -> None:\n    sa.create_engine('postgresql://b')\n    Redis.from_url('redis://b')\n"
        "    AsyncClient()\n    openai.AsyncOpenAI()\n"
    )
    findings = _check_tree(tmp_path, monkeypatch, {"app/db_a.py": mod_a, "app/db_b.py": mod_b})
    assert len(findings) == 8
    assert all(finding.check_id == CHECK_ID and finding.severity == Severity.ERROR for finding in findings)
    expected = {(p, line) for p in ("app/db_a.py", "app/db_b.py") for line in (6, 7, 8, 9)}
    assert {(finding.path, finding.line) for finding in findings} == expected
    assert any("app/db_b.py" in finding.message and "lifespan" in finding.message for finding in findings)


def test_keys_boto3_client_by_service_name_and_allows_distinct_services(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    distinct = {
        "app/storage.py": "import boto3\ndef s3() -> object:\n    return boto3.client('s3')\n",
        "app/queue.py": "import boto3\ndef sqs() -> object:\n    return boto3.client('sqs')\n",
    }
    assert _check_tree(tmp_path / "distinct", monkeypatch, distinct) == []

    duplicate = {
        "app/storage.py": "import boto3\ndef s3() -> object:\n    return boto3.client('s3')\n",
        "app/uploads.py": "from boto3 import client\ndef up() -> object:\n    return client(service_name='s3')\n",
    }
    findings = _check_tree(tmp_path / "dup", monkeypatch, duplicate)
    assert [(finding.path, finding.line, finding.severity) for finding in findings] == [
        ("app/storage.py", 3, Severity.ERROR),
        ("app/uploads.py", 3, Severity.ERROR),
    ]
    assert all('boto3.client("s3")' in finding.message for finding in findings)


def test_flags_duplicate_base_settings_subclass_and_allows_single_provider(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    single = {
        "app/config.py": (
            "from functools import lru_cache\n"
            "from pydantic_settings import BaseSettings\n"
            "class AppSettings(BaseSettings):\n"
            "    env: str = 'dev'\n"
            "@lru_cache\n"
            "def get_settings() -> AppSettings:\n"
            "    return AppSettings()\n"
        ),
        "app/worker.py": "from app.config import get_settings\ndef run() -> str:\n    return get_settings().env\n",
    }
    assert _check_tree(tmp_path / "single", monkeypatch, single) == []

    duplicated = {
        "app/config.py": single["app/config.py"],
        "app/worker.py": "from .config import AppSettings as Cfg\ndef run() -> str:\n    return Cfg().env\n",
    }
    findings = _check_tree(tmp_path / "dup", monkeypatch, duplicated)
    assert [(finding.path, finding.line) for finding in findings] == [("app/config.py", 7), ("app/worker.py", 3)]
    assert all("@lru_cache" in finding.message and "AppSettings" in finding.message for finding in findings)


def test_exempts_tests_migrations_alembic_scripts_and_main_and_allows_single_module(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    tree = {
        "app/db.py": (
            "from sqlalchemy import create_engine\n"
            "def make() -> tuple[object, object]:\n"
            "    return create_engine('sqlite:///a'), create_engine('sqlite:///b')\n"
        ),
        "tests/test_db.py": "from sqlalchemy import create_engine\ndef t() -> object:\n    return create_engine('sqlite://')\n",
        "migrations/001_init.py": "from sqlalchemy import create_engine\ndef m() -> object:\n    return create_engine('sqlite://')\n",
        "alembic/env.py": "from sqlalchemy import create_engine\ndef e() -> object:\n    return create_engine('sqlite://')\n",
        "scripts/seed.py": "from sqlalchemy import create_engine\ndef s() -> object:\n    return create_engine('sqlite://')\n",
        "app/__main__.py": "from sqlalchemy import create_engine\ndef main() -> object:\n    return create_engine('sqlite://')\n",
    }
    assert _check_tree(tmp_path, monkeypatch, tree) == []


def test_reports_only_checked_files_when_scanning_subset_of_git_repo(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    repo = tmp_path / "repo"
    repo.mkdir()
    run_git(repo, "init")
    tree = {
        "app/a.py": "import httpx\ndef a() -> object:\n    return httpx.AsyncClient()\n",
        "app/b.py": "import httpx\ndef b() -> object:\n    return httpx.AsyncClient()\n",
    }
    findings = _check_tree(repo, monkeypatch, tree, only=["app/a.py"])
    assert [(finding.path, finding.line) for finding in findings] == [("app/a.py", 3)]
    assert "app/b.py" in findings[0].message


def test_scopes_singletons_per_monorepo_app_manifest(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    tree = {
        "apps/api/pyproject.toml": '[project]\nname = "api"\n',
        "apps/api/main.py": "import httpx\ndef client() -> object:\n    return httpx.AsyncClient()\n",
        "apps/worker/pyproject.toml": '[project]\nname = "worker"\n',
        "apps/worker/main.py": "import httpx\ndef client() -> object:\n    return httpx.AsyncClient()\n",
    }
    assert _check_tree(tmp_path, monkeypatch, tree) == []


def test_unrelated_same_named_non_settings_class_and_deep_attr_chain(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    deep_chain = "obj" + ".a" * 1200 + "()\n"
    tree = {
        "app/a.py": (
            "from pydantic_settings import BaseSettings\n"
            "class Settings(BaseSettings):\n    env: str = 'prod'\n"
            "def load() -> Settings:\n    return Settings()\n"
        ),
        "app/b.py": (
            "from pydantic import BaseModel\n"
            "class Settings(BaseModel):\n    theme: str = 'dark'\n"
            "def ui() -> Settings:\n    return Settings()\n"
        ),
        "app/deep.py": f"def run(obj: object) -> object:\n    return {deep_chain}",
    }
    assert _check_tree(tmp_path, monkeypatch, tree) == []
