from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"

PY_GLOBAL_NONLOCAL_AND_ITEMS_FLAGGED = """import os

ENV = os.environ


def global_conditional_and_read_before_clear(flag: bool):
    global ENV
    if flag:
        ENV = {"SAFE": "1"}
    r1 = ENV["COND_CLEAR"]
    copy = dict(ENV)
    return r1, copy["ALIAS_AFTER_COND"]


def global_read_before_clear_and_try():
    global ENV
    r1 = ENV["BEFORE_CLEAR"]
    ENV = {}
    return r1


def global_try_clear():
    global ENV
    try:
        work()
        ENV = {}
    except ValueError:
        return ENV["IN_EXCEPT"]
    return None


def global_else_sibling(flag: bool):
    global ENV
    if flag:
        ENV = ENV | {"EXTRA": "1"}
    else:
        return ENV["IN_ELSE"]
    return None


def nonlocal_cases(flag: bool):
    env = os.environ

    def inner_cond():
        nonlocal env
        if flag:
            env = {}
        return env["NONLOCAL_COND"]

    def inner_before():
        nonlocal env
        val = env["NONLOCAL_BEFORE"]
        env = {}
        return val

    return inner_cond(), inner_before()


def items_copies():
    e1 = dict(os.environ.items())
    r1 = e1["DICT_ITEMS"]
    e2 = {k: v for k, v in os.environ.items()}
    r2 = e2["COMP_ITEMS"]
    return r1, r2
"""

PY_GLOBAL_CLEAR_AND_TERNARY_CLEAN = """import os
import subprocess

ENV = os.environ


def global_unconditional_clear_and_ternary(use_system: bool):
    global ENV
    ENV = {}
    copy = dict(ENV)
    r1 = copy["SAFE_COPY"]
    r2 = ENV["SAFE_GLOBAL"]
    env = {"API_KEY": "demo"}
    r3 = subprocess.run(["cmd"], env=(env := os.environ)) if use_system else env["API_KEY"]
    env2 = {"API_KEY": "demo"}
    r4 = (env2 := os.environ) if env2["API_KEY"] else {}
    return r1, r2, r3, r4
"""

JS_SWITCH_EXITS_TERNARY_AND_ENTRIES_CLEAN = """import { spawn } from "node:child_process";

export function switchTryIfAndTernary(kind, flag) {
  let env = { API_KEY: "demo" };
  switch (kind) {
    case 1:
      env = process.env;
      try { spawn("cmd", [], { env }); break; } finally { cleanup(); }
    case 2:
      return env.API_KEY;
  }
  let env2 = { API_KEY: "demo" };
  switch (kind) {
    case 1:
      env2 = process.env;
      if (flag) { spawn("a", [], { env: env2 }); break; } else { spawn("b", [], { env: env2 }); break; }
    case 2:
      return env2.API_KEY;
  }
  let env3 = { API_KEY: "demo" };
  const res = flag ? (env3 = process.env, spawn("cmd", [], { env: env3 }), "ok") : env3.API_KEY;
  const entries = Object.entries(process.env);
  inspect(entries);
  return res;
}
"""

JS_FROM_ENTRIES_AND_POST_SWITCH_FLAGGED = """export function fromEntriesAndPostSwitch(kind) {
  const env = Object.fromEntries(Object.entries(process.env));
  const r1 = env.FROM_ENTRIES_KEY;
  let env2 = { API_KEY: "demo" };
  switch (kind) {
    case 1:
      env2 = process.env;
      try { break; } finally { cleanup(); }
  }
  const r2 = env2.AFTER_SWITCH_BREAK;
  return [r1, r2];
}
"""


def test_python_global_nonlocal_and_items_copies_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flagged.py": PY_GLOBAL_NONLOCAL_AND_ITEMS_FLAGGED})
    assert rule_findings(report, CHECK_ID) == [
        (10, "warning"),
        (12, "warning"),
        (17, "warning"),
        (28, "warning"),
        (37, "warning"),
        (48, "warning"),
        (52, "warning"),
        (61, "warning"),
        (63, "warning"),
    ]


def test_python_global_clear_and_ternary_siblings_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.py": PY_GLOBAL_CLEAR_AND_TERNARY_CLEAN})
    assert rule_findings(report, CHECK_ID) == []


def test_script_switch_try_if_exits_ternary_and_entries_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.js": JS_SWITCH_EXITS_TERNARY_AND_ENTRIES_CLEAN})
    assert rule_findings(report, CHECK_ID) == []


def test_script_from_entries_and_post_switch_break_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flagged.js": JS_FROM_ENTRIES_AND_POST_SWITCH_FLAGGED})
    assert rule_findings(report, CHECK_ID) == [
        (3, "warning"),
        (10, "warning"),
    ]
