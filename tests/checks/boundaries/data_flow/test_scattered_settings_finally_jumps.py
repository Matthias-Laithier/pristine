from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"

PY_FINALLY_JUMP_AND_GLOBAL_AUG_FLAGGED = """import os

ENV = os.environ


def finally_jump_blocks_promotion(items):
    env = {}
    for item in items:
        env = os.environ
        try:
            may_raise()
            env = {}
        finally:
            if item:
                break
    r1 = env["AFTER_TRY_FINALLY_BREAK"]
    env2 = {}
    for item in items:
        env2 = os.environ
        try:
            may_raise()
        except ValueError:
            env2 = {}
        else:
            env2 = {}
        finally:
            if item:
                continue
    r2 = env2["AFTER_TRY_ELSE_FINALLY_CONT"]
    return r1, r2


def global_aug_assign_preserves_module_env():
    global ENV
    a = ENV["BEFORE_AUG"]
    ENV |= {"EXTRA": "1"}
    b = ENV["AFTER_AUG"]
    return a, b
"""

JS_FINALLY_JUMP_ISOMORPHIC_AND_FOR_INC_FLAGGED = """function finallyJumpBlocksPromotion(items, x) {
  let e1 = {};
  for (const item of items) {
    e1 = process.env;
    try { mayThrow(); e1 = {}; } finally { if (item) break; }
  }
  const r1 = e1.FOR_TRY_FINALLY_BREAK;
  let e2 = {};
  for (const item of items) {
    e2 = process.env;
    try { mayThrow(); e2 = {}; } catch { mayThrow2(); e2 = {}; } finally { if (item) continue; }
  }
  const r2 = e2.FOR_TRY_CATCH_FINALLY_CONT;
  let e3 = {};
  switch (x) {
    case 1:
      e3 = process.env;
      try { mayThrow(); e3 = {}; } finally { break; }
  }
  const r3 = e3.SWITCH_TRY_FINALLY_BREAK;
  return [r1, r2, r3];
}

function isomorphicAssignAndForIncrement(n) {
  let e1 = null;
  Object.assign(e1 ??= {}, process.env);
  const r1 = e1.NULLISH_ASSIGN;
  let e2 = null;
  Object.assign(e2 ||= {}, process.env);
  helper(e2);
  const iso = (typeof process !== "undefined" && process.env) || {};
  const r2 = iso.ISOMORPHIC_KEY;
  let e3 = process.env;
  for (let i = 0; i < n; i++, e3 = {}) {}
  const r3 = e3.FOR_INCREMENT_CLEAR;
  return [r1, r2, r3];
}
"""

JS_INSPECTION_BUILTINS_CLEAN = """function inspectProcessEnv() {
  return [
    Boolean(process.env),
    Boolean(process?.env),
    Boolean(typeof process !== "undefined" && process.env),
    Array.isArray(process.env),
    Object.getPrototypeOf(process.env),
  ];
}
"""


def test_python_finally_jump_and_global_aug_assign_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flagged.py": PY_FINALLY_JUMP_AND_GLOBAL_AUG_FLAGGED})
    assert rule_findings(report, CHECK_ID) == [
        (16, "warning"),
        (29, "warning"),
        (35, "warning"),
        (37, "warning"),
    ]


def test_script_finally_jump_isomorphic_and_for_increment_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flagged.js": JS_FINALLY_JUMP_ISOMORPHIC_AND_FOR_INC_FLAGGED})
    assert rule_findings(report, CHECK_ID) == [
        (7, "warning"),
        (13, "warning"),
        (20, "warning"),
        (27, "warning"),
        (30, "warning"),
        (32, "warning"),
        (35, "warning"),
    ]


def test_script_inspection_builtins_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.js": JS_INSPECTION_BUILTINS_CLEAN})
    assert rule_findings(report, CHECK_ID) == []
