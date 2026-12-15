from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"

PY_GUARD_TRY_FINALLY_AND_CLASS_IMPORT_CLEAN = """import os
from .custom import environ


class Namespace:
    from os import environ


def guard_if_elif_try_finally_and_try_else(env: dict[str, str], a: bool, b: bool):
    if a:
        env = {"API_KEY": "local"}
    else:
        return None
    r1 = env["API_KEY"]
    x = os.environ
    if a:
        x = {"k": "1"}
    elif b:
        x = {"k": "2"}
    else:
        raise ValueError("bad")
    r2 = x["API_KEY"]
    y = os.environ
    try:
        y = {}
    finally:
        cleanup()
    r3 = y["API_KEY"]
    z = os.environ
    try:
        parse()
    except ValueError:
        return None
    else:
        z = {}
    r4 = z["API_KEY"]
    return r1, r2, r3, r4, environ["CLASS_UNBLEED"]
"""

PY_SOUNDNESS_FLAGGED = """import os


def try_handler_reads_for_proven_and_nested_retaint(a: bool, b: bool, items, pairs):
    x = os.environ
    try:
        risky()
        x = {}
    except Exception:
        return x["IN_EXCEPT"]
    y = os.environ
    for y in items:
        pass
    r1 = y["AFTER_FOR"]
    z = os.environ
    for _, z in pairs:
        pass
    r2 = z["AFTER_TUPLE_FOR"]
    w = os.environ
    if a:
        w = {}
        if b:
            w = os.environ
        else:
            pass
    else:
        w = {}
    r3 = w["NESTED_RETAINT"]
    c = (
        # comment
        os.environ
    )
    return r1, r2, r3, c["PAREN_COMMENT"]
"""

TS_ELSE_COMMENT_GUARD_AND_TRY_FINALLY_CLEAN = """export function elseCommentGuardAndTryFinally(
  a: boolean,
  b: boolean,
  env: Record<string, string>,
) {
  let x: Record<string, string | undefined> = process.env;
  if (a) {
    console.log("a");
  } else /* fallback */ {
    x = {};
    const inside = x.API_KEY;
    console.log(inside);
  }
  let y: Record<string, string | undefined> = {};
  if (a) { y = {}; } else // comment
  { y = process.env; return; }
  const r1 = y.API_KEY;
  if (b) { env = {}; } else { return undefined; }
  const r2 = env.API_KEY;
  let z: any = process.env;
  if (a) { z = {}; } else if (b) { z = {}; } else { throw new Error("bad"); }
  const r3 = z.API_KEY;
  let p: any = process;
  if (a) { p = { env: { API_KEY: "1" } }; } else { return undefined; }
  const r4 = p.env.API_KEY;
  let t: any = process.env;
  try { t = {}; } finally { cleanup(); }
  return [r1, r2, r3, r4, t.API_KEY];
}
"""

TS_SOUNDNESS_FLAGGED = """const proc = require(/* node */ "node:process");

export function catchClosureForAndComments(
  items: any[],
  onClose: (cb: () => void) => void,
  envMap: Map<string, string>,
) {
  let x: any = process.env;
  try {
    risky();
    x = {};
  } catch (e) {
    return x.IN_CATCH;
  }
  let p: any = process;
  try {
    risky();
    p = { env: { API_KEY: "1" } };
  } catch {
    return p.env.PROC_IN_CATCH;
  }
  let f: any = process.env;
  for (f of items) {}
  const r1 = f.AFTER_FOR;
  let c: any = process.env;
  onClose(() => { c = {}; });
  const r2 = c.AFTER_CLOSURE;
  const r3 = (/* comment */ process.env).PAREN_COMMENT;
  const r4 = proc.env.REQ_COMMENT;
  const r5 = envMap.get(/* key */ "MAP_COMMENT");
  return [r1, r2, r3, r4, r5];
}
"""


def test_python_guard_try_finally_try_else_and_class_import_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.py": PY_GUARD_TRY_FINALLY_AND_CLASS_IMPORT_CLEAN})
    assert rule_findings(report, CHECK_ID) == []


def test_python_try_handler_reads_proven_for_nested_retaint_and_comment_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flagged.py": PY_SOUNDNESS_FLAGGED})
    assert rule_findings(report, CHECK_ID) == [
        (10, "warning"),
        (14, "warning"),
        (18, "warning"),
        (28, "warning"),
        (33, "warning"),
    ]


def test_script_else_comment_guard_procs_and_try_finally_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.ts": TS_ELSE_COMMENT_GUARD_AND_TRY_FINALLY_CLEAN})
    assert rule_findings(report, CHECK_ID) == []


def test_script_catch_reads_proven_for_closure_and_inline_comments_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flagged.ts": TS_SOUNDNESS_FLAGGED})
    assert rule_findings(report, CHECK_ID) == [
        (13, "warning"),
        (20, "warning"),
        (24, "warning"),
        (27, "warning"),
        (28, "warning"),
        (29, "warning"),
        (30, "warning"),
    ]
