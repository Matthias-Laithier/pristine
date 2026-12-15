import pytest

from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"

TS_LEXICAL_AND_ALIASES = """const MODULE_ENV = process.env;

export function moduleAlias() {
  return MODULE_ENV.DATABASE_URL;
}

export function chainedAndLetAliases() {
  const first = process.env;
  const second = first;
  let delayed;
  delayed = process.env;
  const spread = { ...process.env };
  const assigned = Object.assign({}, process.env);
  const casted = (process.env as Record<string, string>);
  return [second.DATABASE_URL, delayed.REDIS_URL, spread.POSTGRES_HOST, assigned.POSTGRES_DB, casted.API_KEY];
}

export function blockShadowPreservesOuter(env: NodeJS.ProcessEnv, cond: boolean) {
  if (cond) {
    const env = { DATABASE_URL: "local" };
    console.info(env.DATABASE_URL);
  }
  return env.DATABASE_URL;
}

export function reassignedParamIsClean(env: NodeJS.ProcessEnv) {
  env = { DATABASE_URL: "local" };
  return env.DATABASE_URL;
}

export function nestedDestructureAndForwarding() {
  const { env: { DATABASE_URL } } = process;
  const raw = process.env;
  const { env } = require("node:process");
  return [
    DATABASE_URL,
    parseDb(raw),
    parseDb({ env: process.env }),
    parseDb({ ...process.env }),
    new DbService(process.env),
    globalThis.process.env.SECRET_KEY,
    env.CJS_KEY,
    processConfig(process.env),
  ];
}
"""

TS_TYPES_AND_ESM = """import process from "node:process";
import * as proc from "process";
import { env, env as procEnv } from "node:process";

export function esmAndOptionalChain(cfg?: NodeJS.ProcessEnv | undefined) {
  return [
    process.env?.API_URL,
    proc.env["DB_HOST"],
    env.DATABASE_URL,
    procEnv["POSTGRES_USER"],
    cfg?.REDIS_URL,
  ];
}

export function readonlyAndMapGet(
  ro: Readonly<NodeJS.ProcessEnv>,
  environ: { readonly [key: string]: string | undefined },
  envVars: Map<string, string>,
  { DESTRUCTURED_KEY }: Readonly<NodeJS.ProcessEnv>,
  { DEFAULT_KEY } = process.env,
) {
  return [
    ro.RO_KEY,
    environ.SIG_KEY,
    envVars.get("MAP_KEY"),
    DESTRUCTURED_KEY,
    DEFAULT_KEY,
  ];
}
"""

TS_FALSE_POSITIVE_TRAPS = """import { spawn } from "node:child_process";
import { loadConfig } from "./config";

export function outerShadows(env: NodeJS.ProcessEnv, items: Array<Record<string, string>>, cond: boolean) {
  const a = env;
  if (cond) {
    const a = { DATABASE_URL: "local" };
    console.info(a.DATABASE_URL);
  }
  function innerParam({ env }: { env: CustomEnv }) {
    return env.DATABASE_URL;
  }
  function innerDestructure(obj: { env: CustomEnv }) {
    const { env } = obj;
    return env.DATABASE_URL;
  }
  for (const env of items) {
    console.info(env.DATABASE_URL);
  }
  return [innerParam, innerDestructure];
}

export function validPatterns(env: NodeJS.ProcessEnv, workerEnv: WorkerEnv, scores: Record<string, number>) {
  const cfg = loadConfig(process.env);
  const { MISTRAL_API_KEY: _drop, ...clean } = env;
  const hasPath = process.env.hasOwnProperty("PATH");
  const schema = z.object({ DATABASE_URL: z.string() })
    .refine((env) => Boolean(env.DATABASE_URL))
    .superRefine((env, ctx) => { if (!env.DATABASE_URL) ctx.addIssue({}); })
    .transform((env) => env.DATABASE_URL);
  spawn("git", ["status"], { env: process.env });
  runCommand(["git", "status"], process.env);
  return [cfg, clean, hasPath, schema, workerEnv.DATABASE_URL, scores.MAX_SCORE];
}
"""


def test_script_lexical_scopes_aliases_spreads_and_forwarding(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/aliases.ts": TS_LEXICAL_AND_ALIASES})
    assert rule_findings(report, CHECK_ID) == [
        (4, "warning"),
        (15, "warning"),
        (23, "warning"),
        (32, "warning"),
        (37, "warning"),
        (38, "warning"),
        (39, "warning"),
        (40, "warning"),
        (41, "warning"),
        (42, "warning"),
        (43, "warning"),
    ]


def test_script_esm_imports_readonly_types_map_get_and_destructured_params(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/types.ts": TS_TYPES_AND_ESM})
    assert rule_findings(report, CHECK_ID) == [
        (7, "warning"),
        (8, "warning"),
        (9, "warning"),
        (10, "warning"),
        (11, "warning"),
        (19, "warning"),
        (20, "warning"),
        (23, "warning"),
        (24, "warning"),
        (25, "warning"),
    ]


def test_script_false_positive_traps_stay_clean(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/clean.ts": TS_FALSE_POSITIVE_TRAPS})
    assert rule_findings(report, CHECK_ID) == []


@pytest.mark.parametrize("ext", ["js", "jsx", "ts", "tsx", "mjs", "cjs", "mts", "cts"])
def test_all_script_extensions_report_scattered_reads(run_pristine: RunPristine, ext: str) -> None:
    _, report = run_pristine({f"app/db.{ext}": "export function load(env) {\n  return env.DATABASE_URL;\n}\n"})
    assert rule_findings(report, CHECK_ID) == [(2, "warning")]


@pytest.mark.parametrize(
    ("path", "expected"),
    [
        ("apps/web/vite.config.ts", []),
        ("drizzle.config.ts", []),
        ("eslint.config.mjs", []),
        ("src/config/db.ts", []),
        ("src/settings/auth.ts", []),
        ("src/services/billing.config.ts", [(1, "warning")]),
        ("src/config-loader.ts", [(1, "warning")]),
        ("main.ts", [(1, "warning")]),
    ],
)
def test_script_config_path_boundaries(run_pristine: RunPristine, path: str, expected: list[tuple[int, str]]) -> None:
    _, report = run_pristine({path: "export function load() { return process.env.API_KEY; }\n"})
    assert rule_findings(report, CHECK_ID) == expected
