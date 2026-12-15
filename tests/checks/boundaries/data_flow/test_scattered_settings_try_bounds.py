from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"

PY_TRY_BOUNDED_AND_TERMINATING_CLEAN = """import os
import subprocess


def bounded_try_exits(flag: bool, ctx: dict[str, str]):
    env = ctx
    try:
        if flag:
            env = dict(os.environ)
            return subprocess.run(["sh"], env=env)
    finally:
        cleanup()
    r1 = env["AFTER_TRY_FINALLY"]
    env2 = ctx
    try:
        work()
    except RuntimeError:
        env2 = dict(os.environ)
        return subprocess.run(["sh"], env=env2)
    finally:
        cleanup()
    r2 = env2["AFTER_EXCEPT_FINALLY"]
    env3 = ctx
    try:
        work()
    except RuntimeError:
        return None
    else:
        env3 = dict(os.environ)
        return subprocess.run(["sh"], env=env3)
    finally:
        cleanup()
    r3 = env3["AFTER_ELSE_FINALLY"]
    env4 = ctx
    try:
        env4 = dict(os.environ)
        return subprocess.run(["sh"], env=env4)
    except OSError:
        return None
    r4 = env4["AFTER_ALL_TERM_EXCEPT"]
    return r1, r2, r3, r4


def terminating_try_in_if_and_nested_finally(env: dict[str, str], a: bool, b: bool, ctx: dict[str, str]):
    if a:
        try:
            run(env)
            return None
        except OSError:
            return None
    else:
        env = {}
    r1 = env["AFTER_IF_TRY_TERM"]
    e2 = ctx
    if a:
        try:
            e2 = dict(os.environ)
            return subprocess.run(["sh"], env=e2)
        except OSError:
            return None
    r2 = e2["AFTER_GUARD_TRY"]
    e3 = ctx
    try:
        if a:
            e3 = {}
            if b:
                e3 = os.environ
                return None
        else:
            e3 = {}
        r3 = e3["AFTER_INNER_TERM_IN_TRY"]
    finally:
        cleanup()
    sub = {}
    sub.update(os.environ)
    subprocess.run(["sh"], env=sub)
    return r1, r2, r3
"""

PY_MUTATION_WALRUS_AND_NESTED_FINALLY_FLAGGED = """import os


def update_copy_walrus_and_nested_finally():
    env = {}
    env.update(os.environ)
    r1 = env["UPDATE_READ"]
    helper(env)
    r2 = ((os.environ).copy)()["PAREN_COPY"]
    w = x if (x := os.environ) else {}
    r3 = w["WALRUS_READ"]
    e = {}
    try:
        work()
    except RuntimeError:
        try:
            e = os.environ
            return None
        finally:
            use(e["IN_INNER_FINALLY"])
    finally:
        use(e["IN_OUTER_FINALLY"])
    return r1, r2, r3
"""

TS_TRY_BOUNDED_COMPACT_AND_DEFAULT_CLEAN = """import { spawn } from "node:child_process";

export function boundedTryAndCompact(env: Record<string, string>, a: boolean, mode: string, ctx: Record<string, string>) {
  let e1 = ctx;
  try {
    if (a) { e1 = { ...process.env } as any; return spawn("sh", [], { env: e1 }); }
  } finally { cleanup(); }
  const r1 = e1.AFTER_TRY_FINALLY;
  let e2 = ctx;
  try { work(); } catch { e2 = { ...process.env } as any; return spawn("sh", [], { env: e2 }); } finally { cleanup(); }
  const r2 = e2.AFTER_CATCH_FINALLY;
  let e3 = ctx;
  try {
    switch (mode) { case "a": e3 = { ...process.env } as any; return spawn("sh", [], { env: e3 }); }
  } finally { cleanup(); }
  const r3 = e3.AFTER_SWITCH_TRY_FINALLY;
  if (a) { try { run(env); return; } catch { return; } } else { env = {}; }
  const r4 = env.AFTER_IF_TRY_TERM;
  const sub: Record<string, string> = {};
  Object.assign(sub, process.env);
  spawn("sh", [], { env: sub });
  return [r1, r2, r3, r4];
}

export function compactBounds(env: Record<string, string>, a: boolean) {
  if(a){env={}}else{return}env.APP_TITLE;
  let e2: Record<string, string> = {};
  try{if(a){e2=process.env as any;return}e2.APP_TITLE}catch{}
  let e3: Record<string, string> = {};
  if(a){e3=process.env as any;return}e3.APP_TITLE;
}

export function literalDefault(env = "dev") {
  return env["PROD"];
}
"""

TS_OBJECT_ASSIGN_MUTATION_FLAGGED = """export function objectAssignMutations() {
  const e1: any = {};
  Object.assign(e1, process.env);
  const r1 = e1.STANDALONE_ASSIGN;
  let e2: any = process.env;
  Object.assign(e2 = {}, process.env);
  const r2 = e2.INLINE_CLEAR_ASSIGN;
  let e3: any = process.env;
  const copy = Object.assign(e3 = {}, process.env);
  const r3 = e3.ASSIGNED_TARGET_READ;
  const e4: any = {};
  Object.assign(e4, process.env);
  helper(e4);
  return [r1, r2, r3, copy];
}
"""


def test_python_try_bounded_exits_and_terminating_try_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.py": PY_TRY_BOUNDED_AND_TERMINATING_CLEAN})
    assert rule_findings(report, CHECK_ID) == []


def test_python_update_mutation_paren_copy_walrus_and_nested_finally_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flagged.py": PY_MUTATION_WALRUS_AND_NESTED_FINALLY_FLAGGED})
    assert rule_findings(report, CHECK_ID) == [
        (7, "warning"),
        (8, "warning"),
        (9, "warning"),
        (11, "warning"),
        (20, "warning"),
        (22, "warning"),
    ]


def test_script_try_bounded_compact_and_literal_default_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.ts": TS_TRY_BOUNDED_COMPACT_AND_DEFAULT_CLEAN})
    assert rule_findings(report, CHECK_ID) == []


def test_script_object_assign_mutations_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flagged.ts": TS_OBJECT_ASSIGN_MUTATION_FLAGGED})
    assert rule_findings(report, CHECK_ID) == [
        (4, "warning"),
        (7, "warning"),
        (10, "warning"),
        (13, "warning"),
    ]
