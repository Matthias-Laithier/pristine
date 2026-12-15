from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"

PY_TRY_EXITS_BREAK_RETURN_AND_MULTILINE_FLAGGED = """import os


def try_raise_and_return_to_handlers(flag: bool):
    env = {}
    try:
        if flag:
            env = os.environ
            raise ValueError("boom")
    except ValueError:
        return env.get("IN_EXCEPT")
    env2 = {}
    try:
        env2 = os.environ
        return None
    finally:
        use(env2.get("IN_FINALLY"))
    env3 = {}
    try:
        risky()
    except ValueError:
        env3 = os.environ
        return None
    finally:
        use(env3.get("FROM_EXCEPT_TO_FINALLY"))


def break_before_return_in_loop(items, a: bool, b: bool):
    env = {}
    for _ in items:
        if a:
            env = os.environ
            if b:
                break
            return None
    r1 = env.get("AFTER_BREAK_BEFORE_RETURN")
    env2 = {}
    for _ in items:
        env2 = os.environ
        if a:
            env2 = {}
        else:
            if b:
                break
            return None
    r2 = env2.get("AFTER_ELSE_BREAK_RETURN")
    r3 = (
        os  # comment
        .environ
    ).get("MULTILINE_ATTR")
    return r1, r2, r3
"""

TS_TRY_EXITS_CLOSURES_AND_SWITCH_CONTINUE_FLAGGED = """export function tryThrowAndReturnToCatchFinally(flag: boolean) {
  let env: Record<string, string> = {};
  try {
    if (flag) { env = process.env as any; throw new Error("bad"); }
  } catch {
    return env.IN_CATCH;
  }
  let env2: Record<string, string> = {};
  try {
    env2 = process.env as any;
    return undefined;
  } finally {
    console.log(env2.IN_FINALLY);
  }
}

export function closureReturnsAndNestedAssign(flag: boolean) {
  let env: Record<string, string> = {};
  const init = () => {
    if (flag) { env = process.env as any; return; }
  };
  init();
  const r1 = env.CLOSURE_RETURN_TAINT;
  let env2: Record<string, string> = {};
  const init2 = () => {
    env2 = process.env as any;
    if (flag) { env2 = {}; } else { return; }
  };
  init2();
  const r2 = env2.CLOSURE_ELSE_RETURN;
  let env3: Record<string, string> = {};
  if (flag) {
    env3 = Object.assign(env3 = {}, process.env) as any;
  } else {
    env3 = {};
  }
  const r3 = env3.NESTED_ASSIGN;
  return [r1, r2, r3];
}

export function loopBreakBeforeReturnAndSwitchContinue(items: string[], a: boolean, b: boolean) {
  let env: Record<string, string> = {};
  for (const _ of items) {
    if (a) {
      env = process.env as any;
      if (b) break;
      return undefined;
    }
  }
  const r1 = env.BREAK_BEFORE_RETURN;
  let env2: Record<string, string> = {};
  for (const x of items) {
    env2 = process.env as any;
    switch (x) {
      case "a":
        continue;
    }
    env2 = {};
  }
  const r2 = env2.SWITCH_CONTINUE;
  return [r1, r2];
}
"""

TS_DEFAULT_BEFORE_CASE_CLEAN = """import { spawn } from "node:child_process";

export function defaultBeforeCase(mode: string): string | undefined {
  let env: Record<string, string> = {};
  switch (mode) {
    default:
      env = { ...process.env, MODE: mode } as Record<string, string>;
      spawn("cmd", [], { env });
      break;
    case "safe":
      return env.API_KEY;
  }
  return undefined;
}
"""


def test_python_try_exits_break_before_return_and_multiline_attr_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flagged.py": PY_TRY_EXITS_BREAK_RETURN_AND_MULTILINE_FLAGGED})
    assert rule_findings(report, CHECK_ID) == [
        (11, "warning"),
        (17, "warning"),
        (25, "warning"),
        (36, "warning"),
        (46, "warning"),
        (47, "warning"),
    ]


def test_script_try_exits_closures_switch_continue_and_nested_assign_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flagged.ts": TS_TRY_EXITS_CLOSURES_AND_SWITCH_CONTINUE_FLAGGED})
    assert rule_findings(report, CHECK_ID) == [
        (6, "warning"),
        (13, "warning"),
        (23, "warning"),
        (30, "warning"),
        (37, "warning"),
        (50, "warning"),
        (60, "warning"),
    ]


def test_script_default_before_case_with_break_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.ts": TS_DEFAULT_BEFORE_CASE_CLEAN})
    assert rule_findings(report, CHECK_ID) == []
