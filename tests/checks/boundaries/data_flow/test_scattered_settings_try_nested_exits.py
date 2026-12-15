from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"

PY_TRY_ELSE_SKIP_CLEAN = """import os


def try_terminating_guard_skips_else(cond: bool):
    env = {"API_KEY": "safe"}
    try:
        if cond:
            env = os.environ
            return env["PATH"]
        do_work()
    except ValueError:
        return None
    else:
        send(env)
        return env["API_KEY"]


def try_non_terminating_except_still_skips_else(cond: bool):
    env = {"API_KEY": "safe"}
    try:
        if cond:
            env = os.environ
            return env["PATH"]
        do_work()
    except ValueError:
        log_error()
    else:
        return env["API_KEY"]
    return None
"""

PY_NESTED_TRY_SHORT_CIRCUIT_AND_MOD_UPDATE_FLAGGED = """import os

ENV = os.environ


def nested_try_unbounded_inner(cond: bool, items):
    try:
        try:
            if cond:
                env = os.environ
                risky()
                return None
        except ValueError:
            pass
        return env["AFTER_INNER_TRY"]
    except RuntimeError:
        return None


def nested_try_finally_break(cond: bool, items):
    try:
        for _ in items:
            try:
                if cond:
                    env = os.environ
                    return None
            finally:
                break
        return env["AFTER_FINALLY_BREAK"]
    except RuntimeError:
        return None


def short_circuit_and_module_update(flag: bool):
    env = os.environ
    flag and (env := {})
    r1 = env["AFTER_AND_CLEAR"]
    a = ENV["BEFORE_MOD_UPDATE"]
    ENV.update(os.environ)
    return r1, a
"""

JS_NESTED_TRY_AND_SHORT_CIRCUIT_FLAGGED = """function nestedTryUnboundedInner(cond) {
  let env;
  try {
    try {
      if (cond) {
        env = process.env;
        risky();
        return null;
      }
    } catch (e) {
      log(e);
    }
    return env.AFTER_INNER_CATCH;
  } catch (e) {
    return null;
  }
}

function nestedTryFinallyBreak(cond, items) {
  let env;
  try {
    for (const _ of items) {
      try {
        if (cond) { env = process.env; return null; }
      } finally {
        break;
      }
    }
    return env.AFTER_FINALLY_BREAK;
  } catch (e) {
    return null;
  }
}

function shortCircuitAndTernaryClears(flag) {
  let e1 = process.env;
  flag && (e1 = {});
  const r1 = e1.AFTER_AND_CLEAR;
  let e2 = process.env;
  const _ = flag ? (e2 = {}) : null;
  const r2 = e2.AFTER_TERNARY_CLEAR;
  return [r1, r2];
}
"""


def test_python_try_terminating_guard_skips_else_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.py": PY_TRY_ELSE_SKIP_CLEAN})
    assert rule_findings(report, CHECK_ID) == []


def test_python_nested_try_unbounded_short_circuit_and_mod_update_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flagged.py": PY_NESTED_TRY_SHORT_CIRCUIT_AND_MOD_UPDATE_FLAGGED})
    assert rule_findings(report, CHECK_ID) == [
        (15, "warning"),
        (29, "warning"),
        (37, "warning"),
        (38, "warning"),
    ]


def test_script_nested_try_unbounded_and_short_circuit_clears_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flagged.js": JS_NESTED_TRY_AND_SHORT_CIRCUIT_FLAGGED})
    assert rule_findings(report, CHECK_ID) == [
        (13, "warning"),
        (29, "warning"),
        (38, "warning"),
        (41, "warning"),
    ]
