from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"

PY_CONTROL_FLOW_AND_LOCAL_IMPORTS_CLEAN = """import os
import subprocess
from myapp.cache import get_value

REBOUND_KEY = "API_KEY"
REBOUND_KEY = get_safe_key()


def branch_reclear_and_guard_clause(cond: bool, custom: dict[str, str]):
    env = {}
    if cond:
        env = os.environ
        subprocess.run(["ls"], env=env)
        env = {}
    a = env.get("API_KEY")
    cur = custom
    if cond:
        cur = os.environ
        subprocess.run(["git", "status"], env=cur)
        return None
    b = cur.get("API_KEY")
    return a, b


def try_except_else_and_exhaustive_clear(cond: bool, env: dict[str, str]):
    vars = {}
    try:
        do_work()
    except ValueError:
        vars = os.environ
        subprocess.run(["ls"], env=vars)
    except KeyError:
        return vars.get("API_KEY")
    else:
        return vars.get("OTHER_KEY")
    if cond:
        env = {"API_KEY": "a"}
    else:
        env = {"API_KEY": "b"}
    c = env["API_KEY"]
    try:
        env = {"API_KEY": "safe"}
    except Exception:
        return None
    else:
        d = env["API_KEY"]
    del (os.environ["A"], os.environ["B"])
    return c, d, os.environ.get(REBOUND_KEY)


def helper_local_os_import():
    from os import getenv as get_value
    return get_value("PATH")


def business_logic_unaffected():
    return get_value("API_KEY")


def render_local_non_os():
    from myapp.jinja import environ
    return environ.get("API_KEY")


def other_local_os():
    from os import environ
    return environ.get("PATH")
"""

PY_WALRUS_KEYS_DEEPCOPY_AND_QUOTED_UNION = """import copy
import os


def bypass_probes(env: 'dict[str, str]' | 'None', memo: dict):
    a = (e := os.environ)["WALRUS_KEY"]
    b = "KEYS_VIEW_KEY" in os.environ.keys()
    copied = copy.deepcopy(os.environ, memo)
    return a, b, copied["DEEPCOPY_KEY"], env["QUOTED_UNION_KEY"]
"""

TS_CONTROL_FLOW_MULTILINE_AND_REQUIRE_CLEAN = """import * as config from "./config";
import { spawnSync } from "node:child_process";

export function reclearGuardExhaustiveAndMultiline(cond: boolean, custom: Record<string, string>, env: Record<string, string>) {
  let cur: Record<string, string | undefined> = {};
  if (cond) {
    cur = process.env;
    spawnSync("ls", [], { env: cur });
    cur = {};
  }
  const a = cur.API_KEY;
  let guarded = custom;
  if (cond) {
    guarded = process.env;
    spawnSync("ls", [], { env: guarded });
    return null;
  }
  const b = guarded.API_KEY;
  if (cond) {
    env = { API_KEY: "a" };
  } else {
    env = { API_KEY: "b" };
  }
  const c = env.API_KEY;
  config?.load(process.env);
  Object?.keys(process.env);
  Object
    .assign({}, process.env);
  config
    .load(process.env);
  Reflect.set(process.env, "FOO", "bar");
  Object.defineProperty(process.env, "BAR", { value: "1" });
  return [a, b, c];
}
"""

TS_SHADOW_IMPORT_REQUIRE = """import process = require("./my_process");

export function readShadowedProcess() {
  return process.env.API_KEY;
}
"""

TS_BYPASS_PROBES = """import proc = require("node:process");

export const EXPORTED_KEY = "EXPORTED_APP_KEY";

export function unwrappedKeysExportedConstAndCallbackDefault(items: string[]) {
  const a = process.env[("PAREN_KEY")];
  const b = process.env["AS_CONST_KEY" as const];
  const c = process.env[(EXPORTED_KEY)];
  const d = proc.env.IMPORT_REQ_PROC;
  const e = items.map((x = process.env) => x.CB_DEFAULT_KEY);
  return [a, b, c, d, e];
}
"""


def test_python_reclear_guard_try_else_exhaustive_tuple_del_and_local_imports_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.py": PY_CONTROL_FLOW_AND_LOCAL_IMPORTS_CLEAN})
    assert rule_findings(report, CHECK_ID) == []


def test_python_walrus_keys_view_deepcopy_memo_and_quoted_union_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/probes.py": PY_WALRUS_KEYS_DEEPCOPY_AND_QUOTED_UNION})
    assert rule_findings(report, CHECK_ID) == [(6, "warning"), (7, "warning"), (9, "warning")]


def test_script_reclear_guard_exhaustive_multiline_and_import_require_shadow_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine(
        {"app/clean.ts": TS_CONTROL_FLOW_MULTILINE_AND_REQUIRE_CLEAN, "app/shadow.ts": TS_SHADOW_IMPORT_REQUIRE}
    )
    assert rule_findings(report, CHECK_ID) == []


def test_script_unwrapped_index_exported_const_import_require_proc_and_cb_default_flagged(
    run_pristine: RunPristine,
) -> None:
    _, report = run_pristine({"app/probes.ts": TS_BYPASS_PROBES})
    assert rule_findings(report, CHECK_ID) == [
        (6, "warning"),
        (7, "warning"),
        (8, "warning"),
        (9, "warning"),
        (10, "warning"),
    ]
