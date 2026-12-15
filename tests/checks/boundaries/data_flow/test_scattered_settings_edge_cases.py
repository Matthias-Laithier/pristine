from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"

PY_LOCAL_IMPORTS_AND_COMMENTS_CLEAN = """import os
from os import environ


def local_import_forwarding_exemptions():
    import anyio
    import copy
    import subprocess
    from subprocess import call, check_call, check_output, run
    from types import MappingProxyType
    from myapp import config
    from myapp.settings import load_settings
    from . import config as rel_cfg
    from .settings import load_settings as rel_load
    subprocess.run(["ls"], env=os.environ)
    run(["ls"], env=os.environ)
    call(["ls"], env=os.environ)
    check_call(["ls"], env=os.environ)
    check_output(["ls"], env=os.environ)
    anyio.open_process(["ls"], env=os.environ)
    config.load(os.environ)
    load_settings(os.environ)
    rel_cfg.load(os.environ)
    rel_load(os.environ)
    return copy.deepcopy(os.environ), MappingProxyType(os.environ)


def comments_except_for_nested_and_try_clears(cond: bool, b: bool, env: dict[str, str], items):
    x = {"API_KEY": "safe"}
    if cond:
        x = os.environ
        return x.get("HOME")  # inline comment
    a = x["API_KEY"]
    try:
        do_work()
    except ValueError:
        x = os.environ
        return x.get("HOME")
    except* KeyError:
        x = os.environ
        return x.get("HOME")
    c = x["API_KEY"]
    for _ in items:
        x = os.environ
        return x.get("HOME")
    d = x["API_KEY"]
    if cond:
        x = os.environ
        if b:
            x = {"API_KEY": "one"}
        else:
            x = {"API_KEY": "two"}
    e = x["API_KEY"]
    try:
        env = load_custom()
    except ValueError:
        env = {"API_KEY": "default"}
    f = env["API_KEY"]
    try:
        env2 = os.environ
        env2 = load_custom()
    except ValueError:
        return None
    g = env2["API_KEY"]
    return a, c, d, e, f, g


def local_relative_shadows_environ():
    from .custom import environ
    return environ["API_KEY"]


def nested_terminating_if(a: bool, b: bool):
    e = os.environ
    if a:
        if b:
            return None
        else:
            raise ValueError("bad")
    else:
        e = {}
    return e["SAFE"]
"""

PY_MODULE_RELATIVE_SHADOWS_ENVIRON = """from os import environ
from .custom import environ


def read_local():
    return environ["API_KEY"]
"""

PY_LOCAL_GETENV_AND_PARTIAL_CLEARS = """import os


def local_getenv():
    from os import getenv
    from os import getenv as read_var
    from os import getenvb
    return getenv("K1"), read_var("K2"), getenvb(b"K3")


def partial_inner_clears(cond1: bool, cond2: bool, items):
    x = os.environ
    if cond1:
        if cond2:
            x = {"API_KEY": "fake"}
    else:
        x = {"API_KEY": "other"}
    a = x["API_KEY"]
    y = os.environ
    if cond1:
        y = {"API_KEY": "one"}
    else:
        if cond2:
            y = {"API_KEY": "two"}
    b = y["API_KEY"]
    z = os.environ
    for item in items:
        z = item
    c = z["API_KEY"]
    return a, b, c
"""


def test_python_local_imports_comments_except_for_and_exhaustive_clears_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine(
        {
            "app/clean.py": PY_LOCAL_IMPORTS_AND_COMMENTS_CLEAN,
            "app/mod_shadow.py": PY_MODULE_RELATIVE_SHADOWS_ENVIRON,
        }
    )
    assert rule_findings(report, CHECK_ID) == []


def test_python_local_getenv_and_partial_inner_clears_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flagged.py": PY_LOCAL_GETENV_AND_PARTIAL_CLEARS})
    assert rule_findings(report, CHECK_ID) == [(8, "warning"), (18, "warning"), (25, "warning"), (29, "warning")]
