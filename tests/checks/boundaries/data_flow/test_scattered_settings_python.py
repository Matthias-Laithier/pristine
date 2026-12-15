from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"

PY_ANNOTATIONS = """import os
import typing
from collections.abc import Callable, Mapping, MutableMapping
from typing import Annotated, Optional

DB_KEY = "DATABASE_URL"


def optional_variants(
    env: Annotated[Mapping[str, str], "dep"] | None = None,
    environ: None | Optional[dict[str, typing.Optional[str]]] = None,
) -> tuple[str, str | None]:
    return (env["DATABASE_URL"] if env else ""), (environ.get(DB_KEY) if environ else None)


def kw_pos_and_mutable(*, env: MutableMapping[str, str], environ) -> tuple[str, str]:
    return env["REDIS_URL"], environ.get("QUEUE_URL", "")


def environ_type(mapping: os._Environ[str]) -> str:
    return mapping["SECRET_KEY"]


def non_env_unions(
    env: dict[str, int] | CustomEnv,
    environ: Callable[[os._Environ[str]], None],
    env_map: My_Environ,
    data: Mapping[str, str],
) -> object:
    return env["TOTAL_SCORE"], environ["CALLBACK_KEY"], env_map["CUSTOM_KEY"], data["REGULAR_KEY"]
"""

PY_BYPASSES_AND_FLOW = """import os
import os as operating_system
from collections.abc import Mapping
from types import MappingProxyType


def wrapped_and_inline() -> tuple[object, ...]:
    a = os.environ.copy()["DATABASE_URL"]
    b = dict(os.environ)["POSTGRES_DB"]
    c = os.getenv(default="5432", key="POSTGRES_PORT")
    d = os.environ.pop("TEMP_TOKEN", None)
    e = operating_system.environ["API_KEY"]
    return a, b, c, d, e


def alias_splat_and_parens(env: Mapping[str, str] | None = None) -> str:
    raw = os.environ
    splat = {**os.environ}
    resolved = (
        env or os.environ
    )
    if (walrus := os.environ):
        _ = walrus["WALRUS_KEY"]
    return parse_db(raw) + parse_db({**os.environ}) + splat["SPLAT_KEY"] + resolved["RESOLVED_KEY"]


def bare_annotation_and_closure(env: Mapping[str, str]) -> str:
    env: Mapping[str, str]
    def inner() -> str:
        local_env = env
        return local_env["CLOSURE_KEY"]
    return env["BARE_ANN_KEY"] + inner()


def flow_order_and_non_subprocess(env: Mapping[str, str]) -> str:
    first = env["BEFORE_REASSIGN"]
    env = {"BEFORE_REASSIGN": "local"}
    _ = run_app(os.environ)
    _ = process_config(MappingProxyType(os.environ))
    return first + env["BEFORE_REASSIGN"]
"""

PY_FALSE_POSITIVE_TRAPS = """import asyncio
import os
import subprocess
from collections.abc import Mapping
from os import environ

from app.config import AppConfig
from app.settings.db import load_db_settings


def shadowed_import_param(environ: dict[str, int]) -> int:
    return environ["TOTAL_SCORE"]


def shadowed_import_local() -> str:
    environ = {"API_KEY": "local"}
    return environ["API_KEY"]


def lambda_and_loop_shadows(env: Mapping[str, str], items: list[dict[str, str]]) -> list[str]:
    mapped = list(map(lambda env: env["ITEM_CODE"], items))
    comp = [env["ITEM_CODE"] for env in items]
    out: list[str] = []
    for env in items:
        out.append(env["ITEM_CODE"])
    return mapped + comp + out


def application(environ, start_response):
    return [environ["REQUEST_METHOD"], environ.get("PATH_INFO"), environ.get("HTTP_HOST")]


def config_loader_and_subprocesses(cmd: list[str]) -> None:
    _ = AppConfig.from_env(os.environ)
    _ = load_db_settings(os.environ)
    env = os.environ.copy()
    env["CUSTOM_FLAG"] = "1"
    del env["OLD_FLAG"]
    _ = (env.get("PATH"), env.get("WAYLAND_DISPLAY"), env.get("TZ"))
    subprocess.run(cmd, env=env, check=True, timeout=5)
    subprocess.Popen(cmd, env=os.environ)
    os.execvpe("python", cmd, os.environ)
    run_command(cmd, env=os.environ)
"""


def test_python_annotation_parsing_and_union_guards(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/annotations.py": PY_ANNOTATIONS})
    assert rule_findings(report, CHECK_ID) == [
        (13, "warning"),
        (17, "warning"),
        (21, "warning"),
    ]


def test_python_bypasses_splats_parens_closures_and_flow_order(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/bypasses.py": PY_BYPASSES_AND_FLOW})
    assert rule_findings(report, CHECK_ID) == [
        (8, "warning"),
        (9, "warning"),
        (10, "warning"),
        (11, "warning"),
        (12, "warning"),
        (23, "warning"),
        (24, "warning"),
        (31, "warning"),
        (32, "warning"),
        (36, "warning"),
        (38, "warning"),
        (39, "warning"),
    ]


def test_python_shadowing_wsgi_config_loader_and_subprocesses_are_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.py": PY_FALSE_POSITIVE_TRAPS})
    assert rule_findings(report, CHECK_ID) == []
