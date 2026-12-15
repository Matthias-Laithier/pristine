from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"

PY_SELF_REASSIGN_AND_INLINE = """import copy
import os
from collections.abc import Mapping, MutableMapping
from typing import Union

MODULE_ENV = os.environ


def self_reassign(env: Mapping[str, str]):
    env = {"url": env["DATABASE_URL"]}
    return env


def self_forward(env: os._Environ[str]):
    env = parse_db(env)
    return env


def self_walrus(env: Mapping[str, str]) -> str:
    if (env := env.get("REDIS_URL")):
        return env
    return ""


def inline_and_merge(env: MutableMapping[str, str] | None = None):
    a = (env or os.environ)["DATABASE_URL"]
    b = (env or os.environ).get("REDIS_URL")
    c = (env if env is not None else os.environ)["API_KEY"]
    d = (os.environ | {})["MERGE_KEY"]
    merged = os.environ | {"EXTRA": "1"}
    copied = copy.copy(os.environ)
    return (
        a, b, c, d,
        merged["MERGED_KEY"],
        copied["COPY_KEY"],
        copy.copy(os.environ)["INLINE_COPY"],
        MODULE_ENV["MODULE_KEY"],
        env.pop("POP_KEY", None) if env else None,
        env.copy()["PARAM_COPY"] if env else None,
        dict(env)["PARAM_DICT"] if env else None,
        parse_db(os.environ | {}),
    )


def quoted_and_union_types(env: "Mapping[str, str]", environ: Union[Mapping[str, str], None]):
    return env["QUOTED_KEY"], (environ["UNION_KEY"] if environ else "")
"""

PY_SHADOWING_AND_EXEMPTIONS = """import os
from collections.abc import Mapping
from os import environ

from . import config
from .config import AppSettings
from ..settings import load_settings


def shadowed_wrapped_environ():
    environ = {"API_KEY": "local"}
    a = dict(environ)
    b = {**environ}
    c = environ.copy()["API_KEY"]
    d = dict(environ)["API_KEY"]
    e = dict(environ).get("API_KEY")
    f = (environ).copy()["API_KEY"]
    g = (environ).copy().get("API_KEY")
    return a["API_KEY"], b["API_KEY"], c, d, e, f, g


def loop_with_except_shadows(env: Mapping[str, str], items: list[dict[str, str]]):
    out = []
    for env in items:
        item = env
        out.append(item["ITEM_CODE"])
    with make_ctx() as env:
        out.append(env["CTX_KEY"])
    try:
        raise KeyError("k")
    except KeyError as env:
        out.append(env["ERR_KEY"])
    return out


def relative_and_builtins(env: Mapping[str, str]) -> int:
    _ = AppSettings.from_env(os.environ)
    _ = load_settings(os.environ)
    _ = config.load(os.environ)
    assert isinstance(env, Mapping)
    keys = sorted(os.environ)
    return len(env) + len(keys)


def typed_wsgi_app(environ: Mapping[str, str], start_response):
    return [environ["REMOTE_ADDR"], environ["REQUEST_URI"]]
"""


def test_python_self_reassign_inline_merge_copy_and_module_alias(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flow.py": PY_SELF_REASSIGN_AND_INLINE})
    assert rule_findings(report, CHECK_ID) == [
        (10, "warning"),
        (15, "warning"),
        (20, "warning"),
        (26, "warning"),
        (27, "warning"),
        (28, "warning"),
        (29, "warning"),
        (34, "warning"),
        (35, "warning"),
        (36, "warning"),
        (37, "warning"),
        (38, "warning"),
        (39, "warning"),
        (40, "warning"),
        (41, "warning"),
        (46, "warning"),
    ]


def test_python_wrapped_shadows_with_except_relative_config_builtins_and_wsgi(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.py": PY_SHADOWING_AND_EXEMPTIONS})
    assert rule_findings(report, CHECK_ID) == []
