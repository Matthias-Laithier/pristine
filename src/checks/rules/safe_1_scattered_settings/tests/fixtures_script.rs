pub(super) const SCOPES: &str = "const MODULE_ENV = process.env;\n\
                  \n\
                  export function moduleAlias() {\n\
                  \x20 return MODULE_ENV.DATABASE_URL;\n\
                  }\n\
                  \n\
                  export function chainedAndLetAliases() {\n\
                  \x20 const first = process.env;\n\
                  \x20 const second = first;\n\
                  \x20 let delayed;\n\
                  \x20 delayed = process.env;\n\
                  \x20 const spread = { ...process.env };\n\
                  \x20 const assigned = Object.assign({}, process.env);\n\
                  \x20 const casted = (process.env as Record<string, string>);\n\
                  \x20 return [second.DATABASE_URL, delayed.REDIS_URL, spread.POSTGRES_HOST, assigned.POSTGRES_DB, casted.API_KEY];\n\
                  }\n\
                  \n\
                  export function blockShadowPreservesOuter(env: NodeJS.ProcessEnv, cond: boolean) {\n\
                  \x20 if (cond) {\n\
                  \x20   const env = { DATABASE_URL: \"local\" };\n\
                  \x20   console.info(env.DATABASE_URL);\n\
                  \x20 }\n\
                  \x20 return env.DATABASE_URL;\n\
                  }\n\
                  \n\
                  export function reassignedParamIsClean(env: NodeJS.ProcessEnv) {\n\
                  \x20 env = { DATABASE_URL: \"local\" };\n\
                  \x20 return env.DATABASE_URL;\n\
                  }\n\
                  \n\
                  export function nestedDestructureAndForwarding() {\n\
                  \x20 const { env: { DATABASE_URL } } = process;\n\
                  \x20 const raw = process.env;\n\
                  \x20 const { env } = require(\"node:process\");\n\
                  \x20 return [\n\
                  \x20   DATABASE_URL,\n\
                  \x20   parseDb(raw),\n\
                  \x20   parseDb({ env: process.env }),\n\
                  \x20   parseDb({ ...process.env }),\n\
                  \x20   new DbService(process.env),\n\
                  \x20   globalThis.process.env.SECRET_KEY,\n\
                  \x20   env.CJS_KEY,\n\
                  \x20   processConfig(process.env),\n\
                  \x20 ];\n\
                  }\n";

pub(super) const ESM_READS: &str = "import process from \"node:process\";\n\
                  import * as proc from \"process\";\n\
                  import { env, env as procEnv } from \"node:process\";\n\
                  \n\
                  export function esmAndOptionalChain(cfg?: NodeJS.ProcessEnv | undefined) {\n\
                  \x20 return [\n\
                  \x20   process.env?.API_URL,\n\
                  \x20   proc.env[\"DB_HOST\"],\n\
                  \x20   env.DATABASE_URL,\n\
                  \x20   procEnv[\"POSTGRES_USER\"],\n\
                  \x20   cfg?.REDIS_URL,\n\
                  \x20 ];\n\
                  }\n\
                  \n\
                  export function readonlyAndMapGet(\n\
                  \x20 ro: Readonly<NodeJS.ProcessEnv>,\n\
                  \x20 environ: { readonly [key: string]: string | undefined },\n\
                  \x20 envVars: Map<string, string>,\n\
                  \x20 { DESTRUCTURED_KEY }: Readonly<NodeJS.ProcessEnv>,\n\
                  \x20 { DEFAULT_KEY } = process.env,\n\
                  ) {\n\
                  \x20 return [\n\
                  \x20   ro.RO_KEY,\n\
                  \x20   environ.SIG_KEY,\n\
                  \x20   envVars.get(\"MAP_KEY\"),\n\
                  \x20   DESTRUCTURED_KEY,\n\
                  \x20   DEFAULT_KEY,\n\
                  \x20 ];\n\
                  }\n";

pub(super) const CLEAN_JS: &str = "import { spawn } from \"node:child_process\";\n\
                  import { loadConfig } from \"./config\";\n\
                  \n\
                  export function outerShadows(env: NodeJS.ProcessEnv, items: Array<Record<string, string>>, cond: boolean) {\n\
                  \x20 const a = env;\n\
                  \x20 if (cond) {\n\
                  \x20   const a = { DATABASE_URL: \"local\" };\n\
                  \x20   console.info(a.DATABASE_URL);\n\
                  \x20 }\n\
                  \x20 function innerParam({ env }: { env: CustomEnv }) {\n\
                  \x20   return env.DATABASE_URL;\n\
                  \x20 }\n\
                  \x20 function innerDestructure(obj: { env: CustomEnv }) {\n\
                  \x20   const { env } = obj;\n\
                  \x20   return env.DATABASE_URL;\n\
                  \x20 }\n\
                  \x20 for (const env of items) {\n\
                  \x20   console.info(env.DATABASE_URL);\n\
                  \x20 }\n\
                  \x20 return [innerParam, innerDestructure];\n\
                  }\n\
                  \n\
                  export function validPatterns(env: NodeJS.ProcessEnv, workerEnv: WorkerEnv, scores: Record<string, number>) {\n\
                  \x20 const cfg = loadConfig(process.env);\n\
                  \x20 const { MISTRAL_API_KEY: _drop, ...clean } = env;\n\
                  \x20 const hasPath = process.env.hasOwnProperty(\"PATH\");\n\
                  \x20 const schema = z.object({ DATABASE_URL: z.string() })\n\
                  \x20   .refine((env) => Boolean(env.DATABASE_URL))\n\
                  \x20   .superRefine((env, ctx) => { if (!env.DATABASE_URL) ctx.addIssue({}); })\n\
                  \x20   .transform((env) => env.DATABASE_URL);\n\
                  \x20 spawn(\"git\", [\"status\"], { env: process.env });\n\
                  \x20 runCommand([\"git\", \"status\"], process.env);\n\
                  \x20 return [cfg, clean, hasPath, schema, workerEnv.DATABASE_URL, scores.MAX_SCORE];\n\
                  }\n";

pub(super) const CONFIG_READ: &str = "export function load() { return process.env.API_KEY; }\n";

pub(super) const PUBLIC_READS: &str = "const atStartup = process.env.API_URL;\n\
                  function load() {\n\
                  \x20 return [process.env.API_URL, process.env['TOKEN'],\n\
                  \x20   process.env.NEXT_PUBLIC_URL, process.env.VITE_URL, process.env.PUBLIC_URL,\n\
                  \x20   process.env.PATH, process.env.SystemRoot, process.env.NODE_ENV, process.env.NEXT_RUNTIME,\n\
                  \x20   process.env[dynamicKey]];\n\
                  }\n\
                  function main() { return process.env.API_URL; }\n\
                  function shadowed(process) { return process.env.TOKEN; }\n\
                  function update() { process.env.TOKEN = 'new'; delete process.env.TOKEN; }\n\
                  function enabled() { return !process.env.FEATURE_FLAG; }\n";

pub(super) const FAKE_PROCESS: &str = "import process from './fake';\nfunction load() { return process.env.TOKEN; }";

pub(super) const SIBLING_SCOPES: &str = "function sibling() { const process = fake; return process; }\n\
                  function load() { return process.env.TOKEN; }\n\
                  function destructured(input) { const {process} = input; return process.env.TOKEN; }\n\
                  function renamed({process: unrelated}) { return process.env.TOKEN; }\n\
                  function scopes(input) {\n\
                  \x20 for (const process of input) { consume(process.env.TOKEN); }\n\
                  \x20 try {} catch ({other: process}) { consume(process.env.TOKEN); }\n\
                  \x20 return process.env.TOKEN;\n\
                  }\n";
