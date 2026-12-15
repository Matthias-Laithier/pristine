import pytest

from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"

TS_BLOCK_ORDER_AND_SELF_REASSIGN = """const [{ MODULE_KEY } = process.env] = [];

export function blockThenProcessEnv(cond: boolean) {
  let env: any;
  if (cond) { env = { DATABASE_URL: "local" }; }
  env = process.env;
  return env.DATABASE_URL;
}

export function blockThenLocalClean(cond: boolean) {
  let env = process.env;
  if (cond) { env = process.env; }
  env = { DATABASE_URL: "local" };
  return env.DATABASE_URL;
}

export function postBlockAliasAndVar(cond: boolean) {
  let e: any;
  if (cond) { e = process.env; }
  const alias = e;
  if (cond) { var hoisted = process.env; }
  return [alias.DATABASE_URL, hoisted.HOISTED_KEY];
}

export function selfReassignAndShorthand(env: NodeJS.ProcessEnv) {
  env = { DATABASE_URL: env.DATABASE_URL ?? "" };
  const cur = process.env;
  return [env, parseDb({ env: cur })];
}

export function selfForwardAndShorthand(env: NodeJS.ProcessEnv) {
  const a = parseDb({ env });
  env = parseDb(env);
  return [a, env];
}
"""

TS_INLINE_AND_BYPASSES = """import { parseDb } from "./config.utils";

export function inlineAndDestructure(env?: (NodeJS.ProcessEnv | undefined), envMap?: ReadonlyMap<string, string>) {
  const a = (env ?? process.env).DATABASE_URL;
  const b = (env || process.env).REDIS_URL;
  const c = ({ ...process.env }).API_KEY;
  const { POSTGRES_HOST } = env ?? process.env;
  const { POSTGRES_DB } = { ...process.env };
  const { SECRET_KEY } = Object.assign({}, process.env);
  const frozen = Object.freeze(process.env);
  let ASSIGNED_KEY;
  ({ ASSIGNED_KEY } = process.env);
  let target;
  ({ env: target } = process);
  const { env: defaulted = {} } = process;
  const { ["COMPUTED_KEY"]: comp } = process.env;
  const { "env": quoted } = process;
  return [
    a, b, c, POSTGRES_HOST, POSTGRES_DB, SECRET_KEY, ASSIGNED_KEY, comp,
    frozen.FROZEN_KEY,
    target.TARGET_KEY,
    defaulted.DEFAULTED_KEY,
    quoted.QUOTED_KEY,
    process["env"].BRACKET_KEY,
    global.process.env.GLOBAL_KEY,
    Object.getOwnPropertyDescriptor(process.env, "DESC_KEY")?.value,
    parseDb(process.env),
    envMap?.get("READONLY_MAP_KEY"),
  ];
}
"""

TS_NAMESPACE_CALLBACKS_AND_WORKERS = """import * as config from "./config";
import * as settings from "./settings.js";
import { Worker } from "node:worker_threads";

export function startup(items: Array<Record<string, string>>) {
  config.load(process.env);
  settings.init(process.env);
  new Worker("./worker.js", { env: process.env });
  new Deno.Command("git", { env: process.env });
  return [
    items.map((env) => env.ITEM_CODE),
    items.filter((env) => Boolean(env.PROD)),
    items.find((env) => env.REGION === "us"),
  ];
}
"""


def test_script_block_ordering_var_hoisting_self_reassign_and_shorthand(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/flow.ts": TS_BLOCK_ORDER_AND_SELF_REASSIGN})
    assert rule_findings(report, CHECK_ID) == [
        (7, "warning"),
        (22, "warning"),
        (26, "warning"),
        (28, "warning"),
        (32, "warning"),
        (33, "warning"),
    ]


def test_script_inline_fallbacks_bracket_env_freeze_assign_destructure_and_dotted_stem(
    run_pristine: RunPristine,
) -> None:
    _, report = run_pristine({"app/bypasses.ts": TS_INLINE_AND_BYPASSES})
    assert rule_findings(report, CHECK_ID) == [
        (4, "warning"),
        (5, "warning"),
        (6, "warning"),
        (7, "warning"),
        (8, "warning"),
        (9, "warning"),
        (12, "warning"),
        (16, "warning"),
        (20, "warning"),
        (21, "warning"),
        (22, "warning"),
        (23, "warning"),
        (24, "warning"),
        (25, "warning"),
        (26, "warning"),
        (27, "warning"),
        (28, "warning"),
    ]


def test_script_namespace_config_workers_and_array_callbacks_stay_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.ts": TS_NAMESPACE_CALLBACKS_AND_WORKERS})
    assert rule_findings(report, CHECK_ID) == []


@pytest.mark.parametrize("path", ["prisma.config.ts", "apps/api/prisma.config.ts"])
def test_prisma_config_is_exempt(run_pristine: RunPristine, path: str) -> None:
    _, report = run_pristine({path: "export default function () { return process.env.DATABASE_URL; }\n"})
    assert rule_findings(report, CHECK_ID) == []
