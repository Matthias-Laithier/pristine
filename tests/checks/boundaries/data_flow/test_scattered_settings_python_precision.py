from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"

PY_PROVEN_VS_INFERRED_AND_BYPASSES = """import os
from collections.abc import Mapping
from typing import Union

from .foo import config
from .settings import load_settings


def unannotated_and_generic_typed(env, environment, typed: dict[str, str], **env_vars):
    _ = render(env)
    _ = lookup(environment)
    _ = Sandbox(env=typed)
    _ = json.dumps(typed)
    _ = pass_along(env_vars)
    return env["DATABASE_URL"], env_vars["API_KEY"]


def proven_forwarding_types_and_branches(
    env: (Mapping[str, str]) | (None),
    environ: Mapping[str, Union[str, None]],
    os_env: (os._Environ[str]) | (None),
    raw=os.environ,
    flag: bool = False,
):
    a = b = os.environ
    merged: dict[str, str] = {}
    merged |= os.environ
    splatted = dict(**os.environ)
    if env is None:
        env = {}
    if flag:
        branch = os.environ
    else:
        branch = {}
    with os_env:
        inside_with = os_env["WITH_BODY_KEY"]
    return (
        env["PAREN_KEY"],
        parse_db(os_env),
        parse_db(raw),
        parse_db(**os.environ),
        environ["UNION_VAL"],
        a["CHAIN_A"],
        b["CHAIN_B"],
        merged["AUG_MERGE"],
        splatted["SPLAT_DICT"],
        branch["BRANCH_KEY"],
        inside_with,
        os.environ.setdefault("SETDEF_KEY", "1"),
        os.environ.get(r"RAW_KEY"),
        config(os.environ),
    )


def shadowed_settings_import():
    load_settings = helper
    return load_settings(os.environ)


def membership_bytes_parens_and_consumed_pop():
    flag = "ENABLE_TRACING" in os.environ
    tok = os.environ.pop("CONSUMED_POP", None)
    return flag, tok, os.environ.get(("PAREN_STR")), os.environb[b"BYTE_KEY"]
"""

PY_MODULE_SELF_ALIAS = """from os import environ

environ = dict(environ)


def read_self_aliased():
    return environ["SELF_ALIASED"]
"""

PY_CLEAN_SHADOWS_AND_EXEMPTIONS = """import anyio
import os
from collections.abc import Mapping
from os import environ

from .foo import config


def import_block_and_post_block_shadows(items: list[dict[str, str]], pair: tuple[str, dict[str, str]], x, env: Mapping[str, str]):
    out = [environ["COMP_KEY"] for environ in items]
    for environ in items:
        out.append(environ["LOOP_KEY"])
    for os in items:
        out.append(os.getenv("OS_SHADOW"))
    with make_ctx() as environ:
        out.append(environ["WITH_KEY"])
    try:
        raise KeyError("k")
    except KeyError as environ:
        out.append(environ["ERR_KEY"])
    key, env = pair
    out.append(env["UNPACK_KEY"])
    match x:
        case {"env": env}:
            out.append(env["DICT_MATCH"])
        case Box(k=env):
            out.append(env["CLASS_MATCH"])
        case env:
            out.append(env["MATCH_KEY"])
    return out


def post_for_with_nested_def_and_mutations(env: Mapping[str, str], items, templates):
    for env in templates:
        pass
    after_for = env["TITLE"]
    with open_ctx() as env:
        pass
    after_with = env["STATUS"]
    def env():
        return {"LOCAL": "1"}
    saved = os.environ.copy()
    os.environ.update(saved)
    os.environ["A"], os.environ["B"] = "1", "2"
    del os.environ["A"], os.environ["B"]
    return after_for, after_with, env()["LOCAL"]


def non_env_types_proxies_and_wsgi(env: Mapping[str, None], environ: Mapping[str, str], *args: str, **env_map: dict[str, str]):
    child: dict[str, str] = {}
    child.update(os.environ)
    child.pop("SECRET_KEY", None)
    os.environ.pop("OTHER_SECRET", None)
    os.environ.setdefault("DEFAULT_FLAG", "1")
    _ = config.load(os.environ)
    _ = anyio.open_process(["cmd"], env=os.environ)
    _ = list(enumerate(os.environ)), dict.fromkeys(os.environ)
    return (
        env["NONE_VAL"],
        args,
        env_map["NESTED_DICT"],
        environ["HTTPS"],
        environ["REMOTE_PORT"],
        environ["AUTH_TYPE"],
        os.environ.get("http_proxy"),
        os.environ.get("https_proxy"),
        os.environ.get("no_proxy"),
        os.environ.get("all_proxy"),
        os.environ.get("GITHUB_REPOSITORY"),
    )


def shadowed_os_default_and_wsgi_env(os):
    def inner(x=os.environ):
        return x["API_KEY"]
    def wsgi_app(env, start_response):
        return [env["CUSTOM_WSGI"]]
    return inner(), wsgi_app
"""


def test_python_proven_vs_inferred_forwarding_branches_and_bypasses(run_pristine: RunPristine) -> None:
    _, report = run_pristine(
        {"app/proven.py": PY_PROVEN_VS_INFERRED_AND_BYPASSES, "app/self_alias.py": PY_MODULE_SELF_ALIAS}
    )
    proven_lines = [
        f["line"] for f in report["findings"] if f["check_id"] == CHECK_ID and f["path"].endswith("proven.py")
    ]
    alias_lines = [
        f["line"] for f in report["findings"] if f["check_id"] == CHECK_ID and f["path"].endswith("self_alias.py")
    ]
    assert proven_lines == [15, 36, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 49, 50, 51, 57, 61, 62, 63]
    assert alias_lines == [7]


def test_python_shadows_post_for_with_mutations_and_exemptions_stay_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.py": PY_CLEAN_SHADOWS_AND_EXEMPTIONS})
    assert rule_findings(report, CHECK_ID) == []
