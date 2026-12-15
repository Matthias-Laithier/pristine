import pytest

from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"
SCATTERED_READS = """import os
from os import environ, getenv


def payment_term_days():
    return int(os.environ.get("PAYMENT_TERM_DAYS", "30"))


def billing_region():
    return os.environ["BILLING_REGION"] or getenv("FALLBACK_REGION")


def invoice_bucket():
    return environ.get("INVOICE_BUCKET")
"""
READ_IN_FUNCTION = """import os


def payment_term_days():
    return int(os.environ["PAYMENT_TERM_DAYS"])
"""
UNREPORTED_READS = """import os


def child_environment(names):
    return {name: os.environ[name] for name in names}


def subprocess_path(tool_directory):
    return f"{tool_directory}{os.pathsep}{os.environ.get('PATH', '')}"


def enable_billing_debug():
    os.environ["BILLING_DEBUG"] = "1"
    del os.environ["BILLING_TRACE"]


def pytest_configure(config):
    config.billing_region = os.environ["BILLING_REGION"]
"""
CONSTANT_KEYS = """import os

REGION_VARIABLE = "BILLING_REGION"


def billing_region():
    return os.environ[REGION_VARIABLE]


def invoice_bucket(bucket_variable):
    return os.environ[bucket_variable]
"""
SETTINGS_MODULE = """import os

from pydantic_settings import BaseSettings


class ServiceSettings(BaseSettings):
    region: str


class BillingSettings(ServiceSettings):
    payment_term_days: int


def legacy_region():
    return os.environ["BILLING_REGION"]
"""
EXACT_HOSTED_DB = """from collections.abc import Mapping

from sqlalchemy.engine import URL, make_url
from sqlalchemy.exc import ArgumentError


def hosted_database_url(env: Mapping[str, str]) -> URL:
    try:
        database_url = env.get("DATABASE_URL")
        url = make_url(database_url) if database_url else _platform_url(env)
        if url.drivername not in {"postgres", "postgresql", "postgresql+psycopg"}:
            raise ValueError
        if not url.host or not url.username or not url.database:
            raise ValueError
        if url.port is not None and not 1 <= url.port <= 65535:
            raise ValueError
    except (ArgumentError, KeyError, ValueError):
        raise RuntimeError("Configure PostgreSQL with DATABASE_URL or POSTGRES_* settings") from None
    return url.set(drivername="postgresql+psycopg").update_query_dict({"connect_timeout": "5"})


def _platform_url(env: Mapping[str, str]) -> URL:
    sslmode = env.get("POSTGRES_SSL_MODE")
    return URL.create(
        "postgresql+psycopg",
        username=env["POSTGRES_USER"],
        password=env.get("POSTGRES_PASSWORD"),
        host=env["POSTGRES_HOST"],
        port=int(env.get("POSTGRES_PORT", "5432")),
        database=env["POSTGRES_DB"],
        query={"sslmode": sslmode} if sslmode else {},
    )
"""


def test_reads_inside_functions_are_reported(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"billing.py": SCATTERED_READS})
    assert rule_findings(report, CHECK_ID) == [(6, "warning"), (10, "warning"), (14, "warning")]


def test_writes_dynamic_process_and_pytest_reads_are_exempt(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"billing.py": UNREPORTED_READS})
    assert rule_findings(report, CHECK_ID) == []


@pytest.mark.parametrize(
    ("path", "source"),
    [
        ("settings_loader.py", SETTINGS_MODULE),
        ("billing/config.py", READ_IN_FUNCTION),
        ("billing/settings.py", READ_IN_FUNCTION),
        ("billing/config/database.py", READ_IN_FUNCTION),
        ("billing/settings/database.py", READ_IN_FUNCTION),
        ("tests/test_billing.py", READ_IN_FUNCTION),
    ],
)
def test_config_settings_modules_and_tests_are_exempt(run_pristine: RunPristine, path: str, source: str) -> None:
    _, report = run_pristine({path: source})
    assert rule_findings(report, CHECK_ID) == []


@pytest.mark.parametrize(
    ("files", "expected"),
    [
        ({"billing/__main__.py": READ_IN_FUNCTION}, [(5, "warning")]),
        ({"billing/main.py": READ_IN_FUNCTION}, [(5, "warning")]),
        ({"scripts/backfill.py": READ_IN_FUNCTION}, [(5, "warning")]),
        ({"backfill.py": f"#!/usr/bin/env python3\n{READ_IN_FUNCTION}"}, [(6, "warning")]),
        (
            {"backfill.py": f"{READ_IN_FUNCTION}\n\nif __name__ == '__main__':\n    payment_term_days()\n"},
            [(5, "warning")],
        ),
        (
            {
                "pyproject.toml": '[project.scripts]\napp = "billing.server:main"\n',
                "src/billing/server.py": READ_IN_FUNCTION,
            },
            [(5, "warning")],
        ),
        (
            {
                "billing/__main__.py": "from .server import payment_term_days\npayment_term_days()\n",
                "billing/server.py": READ_IN_FUNCTION,
            },
            [(5, "warning")],
        ),
    ],
)
def test_entrypoints_and_scripts_are_reported(
    run_pristine: RunPristine, files: dict[str, str], expected: list[tuple[int, str]]
) -> None:
    _, report = run_pristine(files)
    assert rule_findings(report, CHECK_ID) == expected


def test_constant_keys_are_resolved_and_computed_keys_skipped(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"billing.py": CONSTANT_KEYS})
    assert rule_findings(report, CHECK_ID) == [(7, "warning")]


@pytest.mark.parametrize(
    ("path", "expected_lines"),
    [
        ("app/db.py", [9, 23, 26, 27, 28, 29, 30]),
        ("app/main.py", [9, 23, 26, 27, 28, 29, 30]),
        ("app/config_loader.py", [9, 23, 26, 27, 28, 29, 30]),
        ("app/config.py", []),
        ("app/settings.py", []),
        ("app/config/db.py", []),
        ("app/settings/db.py", []),
    ],
)
def test_exact_hosted_database_url_snippet_by_path(
    run_pristine: RunPristine, path: str, expected_lines: list[int]
) -> None:
    _, report = run_pristine({path: EXACT_HOSTED_DB})
    assert rule_findings(report, CHECK_ID) == [(line, "warning") for line in expected_lines]
