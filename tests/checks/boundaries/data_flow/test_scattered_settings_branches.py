from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"

PY_SHADOWED_CONSTS_BRANCHES_AND_EXCEPT_STAR = """import os
import subprocess

name = "my_service"
KEY = "MY_APP_KEY"


def shadowed_module_constants(name: str):
    a = os.environ.get(name)
    KEY = "PATH"
    b = os.environ.get(KEY)
    return a, b


def mutually_exclusive_branches(cond: bool, mode: str, custom: dict[str, str]):
    vars = custom
    if cond:
        vars = os.environ
        subprocess.run(["echo"], env=vars)
    else:
        return vars["API_KEY"]
    other = custom
    if mode == "proc":
        other = os.environ
        subprocess.run(["echo"], env=other)
    elif mode == "custom":
        return other["API_KEY"]
    del (os.environ["DEL_PAREN"])
    del [os.environ["DEL_LIST"]]
    return None


def except_star_and_match_splats(env: dict[str, str], payload: object):
    try:
        raise ExceptionGroup("g", [RuntimeError()])
    except* RuntimeError as env:
        return env["EXCEPT_STAR"]
    match payload:
        case {"b": 1, **env}:
            return env["DICT_SPLAT"]
        case [first, *env]:
            return env["LIST_SPLAT"]
    return None
"""

TS_SHADOWED_CONSTS_BRANCHES_AND_BONUSES = """import { spawn } from "node:child_process";

const key = "MY_APP_KEY";

export function shadowedConstantsAndBranches(
  key: string,
  cond: boolean,
  custom: Record<string, string>,
  items: Array<Record<string, string>>,
  emitter: any,
) {
  const dynamicVal = process.env[key];
  let vars = custom;
  if (cond) {
    vars = process.env;
    spawn("echo", [], { env: vars });
  } else {
    return vars.API_KEY;
  }
  delete (process.env.DEL_PAREN);
  Reflect.deleteProperty(process.env, "DEL_REFLECT");
  Object.prototype.hasOwnProperty.call(process.env, "PATH");
  return [
    dynamicVal,
    items.toSorted((a, env) => (env.REGION > a.REGION ? 1 : -1)),
    items.findLastIndex((env) => env.REGION === "us"),
    emitter.once("evt", (env) => env.CODE),
  ];
}

export function localReboundConst() {
  const key = "PATH";
  return process.env[key];
}
"""

TS_STRUCTURED_CLONE_AND_MAP_HAS = """export function bypassChecks(envMap: Map<string, string>) {
  const cloned = structuredClone(process.env);
  const a = cloned.CLONED_KEY;
  const b = envMap.has("MAP_HAS_KEY");
  return [a, b];
}
"""

TS_COMMENTS_CATCH_LOOPS_PROCS_AND_NS_CLEAN = """namespace Internal {
  export const KEY = "API_KEY";
}
let KEY = "PATH";

export function readPath() {
  return process.env[KEY];
}

export function terminatingAndExhaustiveClears(
  env: Record<string, string>,
  cond: boolean,
  b: boolean,
  items: string[],
) {
  let x: Record<string, string | undefined> = { API_KEY: "safe" };
  if (cond) {
    x = process.env;
    return x.HOME; // inline comment
  }
  const a = x.API_KEY;
  try {
    doWork();
  } catch {
    x = process.env;
    return x.HOME;
  }
  const c = x.API_KEY;
  while (cond) {
    x = process.env;
    return x.HOME;
  }
  do {
    x = process.env;
    return x.HOME;
  } while (cond);
  for (const _ of items) {
    x = process.env;
    return x.HOME;
  }
  const d = x.API_KEY;
  if (cond) {
    x = process.env;
    if (b) { x = { API_KEY: "1" }; } else { x = { API_KEY: "2" }; }
  }
  const e = x.API_KEY;
  let p: any = process;
  if (cond) { p = customProc; } else { p = otherProc; }
  const f = p.env.API_KEY;
  try {
    env = loadCustom();
  } catch {
    env = { API_KEY: "default" };
  }
  const g = env.API_KEY;
  Reflect.ownKeys(process.env);
  Object.defineProperties(process.env, {});
  return [a, c, d, e, f, g];
}
"""

TS_PARTIAL_CLEARS = """export function partialInnerClears(cond1: boolean, cond2: boolean, items: any[]) {
  let x: any = process.env;
  if (cond1) {
    if (cond2) { x = { API_KEY: "fake" }; }
  } else {
    x = { API_KEY: "other" };
  }
  const a = x.API_KEY;
  let z: any = process.env;
  for (const item of items) { z = item; }
  const b = z.API_KEY;
  return [a, b];
}
"""


def test_python_shadowed_constants_exclusive_branches_and_except_star_stay_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.py": PY_SHADOWED_CONSTS_BRANCHES_AND_EXCEPT_STAR})
    assert rule_findings(report, CHECK_ID) == []


def test_script_shadowed_constants_exclusive_branches_and_exemptions_stay_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.ts": TS_SHADOWED_CONSTS_BRANCHES_AND_BONUSES})
    assert rule_findings(report, CHECK_ID) == []


def test_script_structured_clone_alias_and_map_has_are_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/bypasses.ts": TS_STRUCTURED_CLONE_AND_MAP_HAS})
    assert rule_findings(report, CHECK_ID) == [(3, "warning"), (4, "warning")]


def test_script_comments_catch_loops_procs_namespace_and_try_clears_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.ts": TS_COMMENTS_CATCH_LOOPS_PROCS_AND_NS_CLEAN})
    assert rule_findings(report, CHECK_ID) == []


def test_script_partial_inner_and_loop_clears_flagged(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flagged.ts": TS_PARTIAL_CLEARS})
    assert rule_findings(report, CHECK_ID) == [(8, "warning"), (11, "warning")]
