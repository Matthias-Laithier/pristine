from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"

TS_PROVEN_CJS_AND_BYPASSES = """import { env } from "node:process";
import { config } from "./app";
import { load } from "./config";

const proc = require("node:process");
const KEY_CONST = "CONST_KEY";

export function shorthandCjsAndBranches(
  typed: (NodeJS.ProcessEnv) | (undefined),
  envMap: Record<string, (string | undefined)>,
  { DESTRUCT_DEFAULT } = { ...process.env },
  flag?: boolean,
) {
  const raw = env;
  const p = process;
  let a: any;
  let b: any;
  a = b = process.env;
  const { env: { NESTED_DEFAULT } = {} } = process;
  const { ["env"]: compEnv } = process;
  const { NODE_ENV: _n, ...restCopy } = process.env;
  let lazyEnv: any;
  lazyEnv ??= process.env;
  if (!envMap) { envMap = {}; }
  let branch: any;
  if (flag) { branch = process.env; } else { branch = {}; }
  const load = helper;
  return [
    parseDb({ env }),
    parseDb({ vars: process.env }),
    parseDb({ envVars: process.env }),
    parseDb({ "env": process.env }),
    parseDb({ raw }),
    parseDb(typed),
    parseDb(restCopy),
    parseDb(lazyEnv),
    envMap.REC_KEY,
    proc.env.CJS_PROC_KEY,
    p.env.ALIAS_PROC_KEY,
    a.CHAIN_A,
    b.CHAIN_B,
    compEnv.COMP_ENV_KEY,
    restCopy.REST_KEY,
    lazyEnv.LAZY_KEY,
    branch.BRANCH_KEY,
    process.env[`TPL_KEY`],
    process.env[KEY_CONST],
    NESTED_DEFAULT,
    DESTRUCT_DEFAULT,
    config(process.env),
    load(process.env),
  ];
}

export function optionsDefault({ env = process.env } = {}) {
  return [env.OPT_DEFAULT_KEY, parseDb(env)];
}

export function optionsAlias({ env: e = process.env } = {}) {
  return e.OPT_ALIAS_KEY;
}

export function optionsTyped({ env }: { env: NodeJS.ProcessEnv }) {
  return [env.OPT_TYPED_KEY, "ENABLE_TRACING" in process.env, typeof process.env.RUNTIME_TYPEOF === "string"];
}

export function restParam({ ...rest }: NodeJS.ProcessEnv) {
  return rest.REST_PARAM_KEY;
}
"""

JS_REQUIRE_SHADOW_PROCESS = """const process = require("node:process");
const { config } = require("./app");

export function readAndForward(e = process.env) {
  return [process.env.DATABASE_URL, e.DEFAULT_KEY, config(process.env)];
}
"""

TS_CLEAN_INFERRED_AMBIENT_AND_SHADOWS = """import cfg = require("./config");
const { load } = require("./config");
const { Worker } = require("node:worker_threads");

export interface EnvReader { read({ API_KEY }: NodeJS.ProcessEnv): string; }
export type ReaderFn = ({ API_KEY }: NodeJS.ProcessEnv) => string;
declare function readEnv({ API_KEY }: NodeJS.ProcessEnv): string;

export function genericForwardAndLazyCjs(env, envMap: Record<string, string>, promise, obj, envs) {
  const { Worker: LazyWorker } = require("node:worker_threads");
  const lazyCfg = require("./config");
  const _ = [
    send(env),
    new Sandbox({ env: envMap }),
    JSON.stringify(envMap),
    load(process.env),
    cfg.init(process.env),
    lazyCfg.load(process.env),
    execAsync("git status", { env: process.env }),
    structuredClone(process.env),
    Object.getOwnPropertyNames(process.env),
    new Worker("./w.js", { env: process.env }),
    new LazyWorker("./w.js", { env: process.env }),
  ];
  ({ API_KEY: process.env.API_KEY } = obj);
  let cur = process.env;
  ({ env: cur } = obj);
  var dup = process.env;
  var { dup } = obj;
  [envMap] = [{ API_KEY: "safe" }];
  return [
    promise.then((env) => env.API_URL).catch((env) => env.CODE),
    Array.from(envs, (env) => env.REGION),
    Object.groupBy(envs, (env) => env.REGION),
    obj.on("x", (env) => env.CODE),
    cur.CLEARED_KEY,
    dup.CLEARED_VAR,
    envMap.ARRAY_CLEARED,
    process.env.http_proxy,
    process.env.https_proxy,
    process.env.no_proxy,
    process.env.GITHUB_REPOSITORY,
  ];
}

export function typeQueryAndForOfClears(
  x: typeof process.env.API_KEY,
  env: Record<string, string>,
  items: Array<Record<string, string>>,
): typeof process.env.API_KEY {
  type Val = typeof env.API_KEY;
  const arr: Array<typeof process.env.API_KEY> = [];
  for (var env of items) { env.LOOP_KEY; }
  const afterVar = env.AFTER_VAR;
  for (env of items) {}
  return [x, arr, afterVar, env.AFTER_BARE] as unknown as typeof process.env.API_KEY;
}

export function localClassAndFnShadow(items) {
  const env = process.env;
  for (var itemEnv of items) { itemEnv.ITEM_CODE; }
  return [inner(), innerClass()];
  function inner() {
    function env() {}
    return env.STATIC_KEY;
  }
  function innerClass() {
    class env {}
    return env.STATIC_KEY;
  }
}
"""


def test_script_shorthand_cjs_rest_logical_branches_and_options_params(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/proven.ts": TS_PROVEN_CJS_AND_BYPASSES, "app/cjs.js": JS_REQUIRE_SHADOW_PROCESS})
    proven_lines = [
        f["line"] for f in report["findings"] if f["check_id"] == CHECK_ID and f["path"].endswith("proven.ts")
    ]
    cjs_lines = [f["line"] for f in report["findings"] if f["check_id"] == CHECK_ID and f["path"].endswith("cjs.js")]
    assert proven_lines == [11, 19, *range(29, 48), 50, 51, 56, 60, 64, 68]
    assert cjs_lines == [5]


def test_script_generic_forward_ambient_lazy_cjs_and_shadows_stay_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine(
        {
            "app/clean.ts": TS_CLEAN_INFERRED_AMBIENT_AND_SHADOWS,
            "app/types.d.ts": "export declare function read({ API_KEY }: NodeJS.ProcessEnv): string;\n",
        }
    )
    assert rule_findings(report, CHECK_ID) == []
