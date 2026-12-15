from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"

PY_TRY_NESTED_CLEAN = """import os
import subprocess


def try_inside_terminating_if_and_guard_inside_try(flag: bool, other: bool):
    env: dict[str, str] = {}
    if flag:
        try:
            env = os.environ
            subprocess.run(["ls"], env=env)
        except OSError:
            pass
        return None
    r1 = env["AFTER_IF_TRY"]
    env2: dict[str, str] = {}
    try:
        if flag:
            env2 = os.environ
            return subprocess.run(["ls"], env=env2)
        r2 = env2["UNREACHABLE_AFTER_GUARD"]
    except OSError:
        return None
    env3: dict[str, str] = {}
    if other:
        env3 = os.environ
        try:
            env3 = {}
        except ValueError:
            return None
    return r1, r2, env3["PROMOTED_TRY_IN_IF"]
"""

PY_EXCEPT_FINALLY_AND_COMMENTED_GETENV_FLAGGED = """import os


def except_else_finally_and_getenv_bypasses(flag: bool):
    env: dict[str, str] = {}
    try:
        may_fail()
    except ValueError:
        env = os.environ
        if flag:
            return None
        env = {}
    finally:
        r1 = env["EXCEPT_TO_FINALLY"]
    env2: dict[str, str] = {}
    try:
        may_fail()
    except ValueError:
        return None
    else:
        env2 = os.environ
        risky()
        env2 = {}
    finally:
        r2 = env2["ELSE_TO_FINALLY"]
    r3 = (
        os  # read setting
        .getenv("COMMENTED_GETENV")
    )
    r4 = (os.getenv)("PAREN_GETENV")
    r5 = (os.environ.get)("PAREN_ENVIRON_GET")
    return r1, r2, r3, r4, r5
"""

TS_TRY_NESTED_CLEAN = """import { spawnSync } from "node:child_process";

export function tryInOuterIfAndGuardInTry(flag: boolean, mode: string) {
  let env: Record<string, string> = {};
  if (flag) {
    try {
      env = process.env as Record<string, string>;
      spawnSync("ls", { env });
    } catch {
      console.error("failed");
    }
    return undefined;
  }
  const r1 = env.AFTER_IF_TRY;
  let env2: Record<string, string> = {};
  try {
    if (flag) {
      env2 = process.env as Record<string, string>;
      return spawnSync("ls", { env: env2 });
    }
    const r2 = env2.UNREACHABLE_AFTER_GUARD;
    switch (mode) {
      case "a":
        env2 = process.env as Record<string, string>;
        return spawnSync("ls", { env: env2 });
      case "b":
        return [r1, r2, env2.UNREACHABLE_SWITCH_CASE];
    }
  } catch {
    return undefined;
  }
  return r1;
}
"""

TS_CATCH_FINALLY_AND_TERNARY_ASSIGN_FLAGGED = """export function catchFinallyAndTernaryAssign(flag: boolean) {
  let env: Record<string, string> = {};
  try {
    mayFail();
  } catch (e) {
    env = process.env as Record<string, string>;
    if (flag) {
      return undefined;
    }
    env = {};
  } finally {
    const r1 = env.CATCH_TO_FINALLY;
    console.log(r1);
  }
  let env2: Record<string, string> = {};
  env2 = flag ? (process.env as Record<string, string>) : env2 = {};
  return env2.SAME_END_TERNARY;
}
"""


def test_python_try_in_terminating_if_and_guard_in_try_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.py": PY_TRY_NESTED_CLEAN})
    assert rule_findings(report, CHECK_ID) == []


def test_python_except_else_finally_and_commented_getenv_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flagged.py": PY_EXCEPT_FINALLY_AND_COMMENTED_GETENV_FLAGGED})
    assert rule_findings(report, CHECK_ID) == [
        (14, "warning"),
        (25, "warning"),
        (27, "warning"),
        (30, "warning"),
        (31, "warning"),
    ]


def test_script_try_in_terminating_if_and_guard_in_try_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.ts": TS_TRY_NESTED_CLEAN})
    assert rule_findings(report, CHECK_ID) == []


def test_script_catch_finally_and_same_end_ternary_assign_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flagged.ts": TS_CATCH_FINALLY_AND_TERNARY_ASSIGN_FLAGGED})
    assert rule_findings(report, CHECK_ID) == [
        (12, "warning"),
        (17, "warning"),
    ]
