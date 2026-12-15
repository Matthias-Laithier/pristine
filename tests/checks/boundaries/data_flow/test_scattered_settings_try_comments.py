from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"

PY_TRY_FINALLY_BREAK_AND_LOCAL_IMPORT_FLAGGED = """import os


def try_taint_clear_read_in_except_and_finally():
    try:
        e = os.environ
        might_raise()
        e = {}
    except Exception:
        return e["IN_EXCEPT"]
    f = {}
    try:
        f = os.environ
        might_raise()
        f = {}
    finally:
        return f["IN_FINALLY"]


def exhaustive_except_and_else_skip_finally():
    e = os.environ
    try:
        might_raise()
        e = {}
    except ValueError:
        e = {}
    finally:
        r1 = e["AFTER_EXCEPT_FINALLY"]
    g = os.environ
    try:
        might_raise()
    except ValueError:
        g = {}
    else:
        g = {}
    finally:
        r2 = g["AFTER_ELSE_FINALLY"]
    return r1, r2


def loop_break_and_local_environ_import(items):
    e = {}
    for x in items:
        e = os.environ
        if x:
            break
        e = {}
    r1 = e["AFTER_BREAK"]
    env = {}
    from os import environ as env
    r2 = env["LOCAL_REIMPORT"]
    return r1, r2
"""

PY_MULTILINE_COMMENTS_FLAGGED = """import os


def multiline_comment_reads(env: dict[str, str], cond: bool):
    a = os.environ.get(
        # API key
        "API_KEY",
    )
    b = os.getenv(
        # secret token
        "SECRET_TOKEN",
    )
    c = env.get(
        # map key
        "MAP_KEY",
    )
    e1 = ({} if cond
        # fallback
        else os.environ)
    d = e1["TERN_KEY"]
    e2 = os.environ.copy(
        # shallow copy
    )
    e = e2["COPY_KEY"]
    e3 = dict(
        os.environ,
        # comment
    )
    f = e3["DICT_KEY"]
    g = ("IN_KEY"
        # comment
        in os.environ)
    h = "KEYS_KEY" in os.environ.keys(
        # comment
    )
    return a, b, c, d, e, f, g, h
"""

TS_TRY_FINALLY_BREAK_COMMENTS_AND_SWITCH_FLAGGED = """export function tryFinallyBreakAndSwitch(cond: boolean, items: boolean[], mode: number) {
  let e: any;
  try { e = process.env; mightThrow(); e = {}; }
  catch (err) { return e.IN_CATCH; }
  let p: any;
  try { p = process; mightThrow(); p = {}; }
  catch (err) { return p.env.PROC_IN_CATCH; }
  let f: any = process.env;
  try { if (cond) return; f = {}; }
  catch (err) { f = {}; }
  finally { log(f.IN_FINALLY); }
  let g: any = {};
  for (const x of items) { g = process.env; if (x) break; g = {}; }
  const r1 = g.AFTER_BREAK;
  let s: any = {};
  switch (mode) {
    case 1: s = process.env;
    case 2: return s.FALLTHROUGH;
  }
  const { [/* key */ "COMP_KEY"]: k } = process.env;
  const { .../* rest */ r } = process.env;
  const copy = { .../* spread */ process.env };
  const r2 = r.REST_KEY;
  const r3 = copy.COPY_KEY;
  return [r1, k, r2, r3];
}
"""

JS_COMMENTS_CLOSURE_AND_NESTED_IF_CLEAN = """function cleanCommentRequireClosureAndNestedIf(a, b, mode) {
  const { load } = require(/* settings */ "./config");
  const { Worker } = require(/* worker */ "node:worker_threads");
  load(process.env);
  new Worker("./w.js", { env: process.env });
  let e = {};
  const setup = () => { e = process.env; e = {}; };
  const r1 = e.AFTER_CLOSURE_CLEAR;
  let f = process.env;
  if (a) {
    if (b) { return null; } else { throw new Error("bad"); }
  } else {
    f = {};
  }
  let s = {};
  switch (mode) {
    case 1: s = process.env; break;
    case 2: return s.AFTER_BREAK_CASE;
  }
  return [setup, r1, f.SAFE];
}
"""


def test_python_try_finally_break_and_local_reimport_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flagged.py": PY_TRY_FINALLY_BREAK_AND_LOCAL_IMPORT_FLAGGED})
    assert rule_findings(report, CHECK_ID) == [
        (10, "warning"),
        (17, "warning"),
        (28, "warning"),
        (37, "warning"),
        (48, "warning"),
        (51, "warning"),
    ]


def test_python_multiline_comments_flagged(run_pristine: RunPristine) -> None:
    _, flagged = run_pristine({"app/comments.py": PY_MULTILINE_COMMENTS_FLAGGED})
    assert rule_findings(flagged, CHECK_ID) == [
        (5, "warning"),
        (9, "warning"),
        (13, "warning"),
        (20, "warning"),
        (24, "warning"),
        (29, "warning"),
        (30, "warning"),
        (33, "warning"),
    ]


def test_script_try_finally_break_switch_and_comments_flagged(run_pristine: RunPristine) -> None:
    _, flagged = run_pristine({"app/flagged.ts": TS_TRY_FINALLY_BREAK_COMMENTS_AND_SWITCH_FLAGGED})
    assert rule_findings(flagged, CHECK_ID) == [
        (4, "warning"),
        (7, "warning"),
        (11, "warning"),
        (14, "warning"),
        (18, "warning"),
        (20, "warning"),
        (23, "warning"),
        (24, "warning"),
    ]


def test_script_comment_require_closure_clear_nested_if_and_break_case_clean(run_pristine: RunPristine) -> None:
    _, clean = run_pristine({"app/clean.js": JS_COMMENTS_CLOSURE_AND_NESTED_IF_CLEAN})
    assert rule_findings(clean, CHECK_ID) == []
