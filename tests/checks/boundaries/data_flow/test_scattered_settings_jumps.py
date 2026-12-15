from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"

PY_OUTER_TERM_LITERAL_DEFAULT_AND_TRY_EXCEPT_CLEAN = """import os
import subprocess


def inner_sibling_inside_terminating_outer(a: bool, b: bool) -> str | None:
    env: dict[str, str] = {}
    if a:
        if b:
            env = {**os.environ, "FOO": "1"}
            subprocess.run(["echo"], env=env)
        else:
            return env.get("API_KEY")
        return None
    return None


def is_prod(env="dev", environment="STAGING") -> bool:
    return "PROD" in env or "PROD" in environment


def earlier_except_clears_later_terminates(env: dict[str, str]) -> str | None:
    try:
        env = load_local()
    except FileNotFoundError:
        env = {}
    except PermissionError:
        return None
    return env.get("API_KEY")
"""

PY_TRY_NESTED_JUMPS_AND_BYPASSES_FLAGGED = """import os


def try_nested_and_loop_jumps(cond: bool, items: list[int], extra: dict[str, str], env: dict[str, str]):
    x: dict[str, str] = {}
    try:
        if cond:
            x = os.environ
            risky()
            x = {}
    except Exception:
        return x.get("IN_NESTED_TRY")
    y: dict[str, str] = {}
    for _ in items:
        y = os.environ
        if cond:
            continue
        y = {}
    r1 = y.get("AFTER_CONTINUE")
    z: dict[str, str] = {}
    for _ in items:
        if cond:
            z = os.environ
            if items:
                break
            z = {}
    r2 = z.get("AFTER_NESTED_BREAK")
    e = dict(os.environ, **extra)
    r3 = e.get("DICT_SPLAT_KEY")
    for env in env.get("HOSTS", "").split(","):
        pass
    from os import environ as local_env
    r4 = local_env.get("my_secret")
    r5 = "PAREN_KEYS" in (os.environ.keys())
    return r1, r2, r3, r4, r5
"""

TS_OUTER_TERM_BRACED_SWITCH_AND_CJS_MEMBER_CLEAN = """import { spawn } from "node:child_process";

const Worker = require("node:worker_threads").Worker;
const load = require("./config").loadConfig;
const load2 = require("./config")["loadConfig"];

export function outerTermAndBracedSwitch(a: boolean, b: boolean, mode: string): string | undefined {
  let env: Record<string, string> = {};
  if (a) {
    if (b) {
      env = { ...process.env, FOO: "1" } as Record<string, string>;
      spawn("echo", [], { env });
    } else {
      return env.API_KEY;
    }
    return undefined;
  }
  switch (mode) {
    case "a": {
      const extra = "1";
      env = { ...process.env, EXTRA: extra } as Record<string, string>;
      spawn("cmd", [], { env });
      break;
    }
    case "b": {
      return env.API_KEY;
    }
  }
  new Worker("./worker.js", { env: process.env });
  load(process.env);
  load2(process.env);
  return undefined;
}
"""

TS_NESTED_TRY_JUMPS_CLOSURE_AND_FOR_ITER_FLAGGED = """export function nestedTryJumpsAndForIter(
  cond: boolean,
  k: number,
  items: number[],
  onClose: (cb: () => void) => void,
  env: Record<string, string>,
) {
  let x: any = {};
  try {
    if (cond) { x = process.env; risky(); x = {}; }
  } catch {
    return x.IN_NESTED_CATCH;
  }
  let p: any = {};
  try {
    if (cond) { p = process; risky(); p = {}; }
  } catch {
    return p.env.PROC_NESTED_CATCH;
  }
  let s: any = {};
  switch (k) {
    case 1:
      s = process.env;
      if (cond) break;
      s = {};
      break;
  }
  const r1 = s.SWITCH_EARLY_BREAK;
  let y: any = {};
  for (const _ of items) { y = process.env; if (cond) continue; y = {}; }
  const r2 = y.LOOP_CONTINUE;
  let c: any = {};
  onClose(() => { c = process.env; if (cond) return; c = {}; });
  const r3 = c.CLOSURE_EARLY_RETURN;
  for (env of (env.HOSTS || "").split(",") as any) {}
  return [r1, r2, r3];
}
"""


def test_python_outer_term_literal_default_and_earlier_except_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.py": PY_OUTER_TERM_LITERAL_DEFAULT_AND_TRY_EXCEPT_CLEAN})
    assert rule_findings(report, CHECK_ID) == []


def test_python_nested_try_jumps_dict_splat_for_iter_and_local_lower_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flagged.py": PY_TRY_NESTED_JUMPS_AND_BYPASSES_FLAGGED})
    assert rule_findings(report, CHECK_ID) == [
        (12, "warning"),
        (19, "warning"),
        (27, "warning"),
        (29, "warning"),
        (30, "warning"),
        (33, "warning"),
        (34, "warning"),
    ]


def test_script_outer_term_braced_switch_and_cjs_member_require_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.ts": TS_OUTER_TERM_BRACED_SWITCH_AND_CJS_MEMBER_CLEAN})
    assert rule_findings(report, CHECK_ID) == []


def test_script_nested_try_jumps_closure_return_and_for_iter_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flagged.ts": TS_NESTED_TRY_JUMPS_CLOSURE_AND_FOR_ITER_FLAGGED})
    assert rule_findings(report, CHECK_ID) == [
        (12, "warning"),
        (18, "warning"),
        (28, "warning"),
        (31, "warning"),
        (34, "warning"),
        (35, "warning"),
    ]
