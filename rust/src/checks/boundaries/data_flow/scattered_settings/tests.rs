use super::*;
use crate::syntax::{Language, ParsedFile};

fn parse(name: &str, text: &str) -> ParsedFile {
    ParsedFile::parse(name.to_string(), Language::Python, text.to_string(), false).expect("parse")
}

fn parse_test(name: &str, text: &str) -> ParsedFile {
    ParsedFile::parse(name.to_string(), Language::Python, text.to_string(), true).expect("parse")
}

fn parse_script(name: &str, text: &str) -> ParsedFile {
    let language = if name.ends_with(".tsx") {
        Language::Tsx
    } else if name.ends_with(".js") || name.ends_with(".jsx") {
        Language::JavaScript
    } else {
        Language::TypeScript
    };
    ParsedFile::parse(name.to_string(), language, text.to_string(), false).expect("parse")
}

fn lines(parsed: &ParsedFile) -> Vec<usize> {
    check_scattered_settings(parsed)
        .into_iter()
        .map(|finding| finding.line)
        .collect()
}

const SCATTERED_READS: &str = "import os\n\
from os import environ, getenv\n\
\n\
\n\
def payment_term_days():\n\
    return int(os.environ.get(\"PAYMENT_TERM_DAYS\", \"30\"))\n\
\n\
\n\
def billing_region():\n\
    return os.environ[\"BILLING_REGION\"] or getenv(\"FALLBACK_REGION\")\n\
\n\
\n\
def invoice_bucket():\n\
    return environ.get(\"INVOICE_BUCKET\")\n";

const READ_IN_FUNCTION: &str = "import os\n\
\n\
\n\
def payment_term_days():\n\
    return int(os.environ[\"PAYMENT_TERM_DAYS\"])\n";

#[test]
fn reads_inside_functions_are_reported() {
    assert_eq!(lines(&parse("billing.py", SCATTERED_READS)), vec![6, 10, 14]);
}

#[test]
fn writes_dynamic_process_and_pytest_reads_are_exempt() {
    let source = "import os\n\
                  \n\
                  \n\
                  def child_environment(names):\n\
                  \x20   return {name: os.environ[name] for name in names}\n\
                  \n\
                  \n\
                  def subprocess_path(tool_directory):\n\
                  \x20   return f\"{tool_directory}{os.pathsep}{os.environ.get('PATH', '')}\"\n\
                  \n\
                  \n\
                  def enable_billing_debug():\n\
                  \x20   os.environ[\"BILLING_DEBUG\"] = \"1\"\n\
                  \x20   del os.environ[\"BILLING_TRACE\"]\n\
                  \n\
                  \n\
                  def pytest_configure(config):\n\
                  \x20   config.billing_region = os.environ[\"BILLING_REGION\"]\n";
    assert!(lines(&parse("billing.py", source)).is_empty());
}

#[test]
fn config_settings_modules_and_tests_are_exempt() {
    for path in [
        "billing/config.py",
        "billing/settings.py",
        "billing/config/database.py",
        "billing/settings/database.py",
    ] {
        assert!(lines(&parse(path, READ_IN_FUNCTION)).is_empty(), "{path}");
    }
    assert!(lines(&parse_test("tests/test_billing.py", READ_IN_FUNCTION)).is_empty());
}

#[test]
fn entrypoints_and_scripts_are_reported() {
    assert_eq!(lines(&parse("billing/__main__.py", READ_IN_FUNCTION)), vec![5]);
    assert_eq!(lines(&parse("billing/main.py", READ_IN_FUNCTION)), vec![5]);
    assert_eq!(lines(&parse("scripts/backfill.py", READ_IN_FUNCTION)), vec![5]);
    assert_eq!(lines(&parse("app/config_loader.py", READ_IN_FUNCTION)), vec![5]);
}

#[test]
fn settings_class_modules_are_exempt() {
    let source = "import os\n\
                  \n\
                  from pydantic_settings import BaseSettings\n\
                  \n\
                  \n\
                  class ServiceSettings(BaseSettings):\n\
                  \x20   region: str\n\
                  \n\
                  \n\
                  class BillingSettings(ServiceSettings):\n\
                  \x20   payment_term_days: int\n\
                  \n\
                  \n\
                  def legacy_region():\n\
                  \x20   return os.environ[\"BILLING_REGION\"]\n";
    assert!(lines(&parse("settings_loader.py", source)).is_empty());
}

#[test]
fn constant_keys_are_resolved_and_computed_keys_skipped() {
    let source = "import os\n\
                  \n\
                  REGION_VARIABLE = \"BILLING_REGION\"\n\
                  \n\
                  \n\
                  def billing_region():\n\
                  \x20   return os.environ[REGION_VARIABLE]\n\
                  \n\
                  \n\
                  def invoice_bucket(bucket_variable):\n\
                  \x20   return os.environ[bucket_variable]\n";
    assert_eq!(lines(&parse("billing.py", source)), vec![7]);
}

#[test]
fn exact_hosted_database_url_snippet_by_path() {
    let source = "from collections.abc import Mapping\n\
                  \n\
                  from sqlalchemy.engine import URL, make_url\n\
                  from sqlalchemy.exc import ArgumentError\n\
                  \n\
                  \n\
                  def hosted_database_url(env: Mapping[str, str]) -> URL:\n\
                  \x20   try:\n\
                  \x20       database_url = env.get(\"DATABASE_URL\")\n\
                  \x20       url = make_url(database_url) if database_url else _platform_url(env)\n\
                  \x20       if url.drivername not in {\"postgres\", \"postgresql\", \"postgresql+psycopg\"}:\n\
                  \x20           raise ValueError\n\
                  \x20       if not url.host or not url.username or not url.database:\n\
                  \x20           raise ValueError\n\
                  \x20       if url.port is not None and not 1 <= url.port <= 65535:\n\
                  \x20           raise ValueError\n\
                  \x20   except (ArgumentError, KeyError, ValueError):\n\
                  \x20       raise RuntimeError(\"Configure PostgreSQL with DATABASE_URL or POSTGRES_* settings\") from None\n\
                  \x20   return url.set(drivername=\"postgresql+psycopg\").update_query_dict({\"connect_timeout\": \"5\"})\n\
                  \n\
                  \n\
                  def _platform_url(env: Mapping[str, str]) -> URL:\n\
                  \x20   sslmode = env.get(\"POSTGRES_SSL_MODE\")\n\
                  \x20   return URL.create(\n\
                  \x20       \"postgresql+psycopg\",\n\
                  \x20       username=env[\"POSTGRES_USER\"],\n\
                  \x20       password=env.get(\"POSTGRES_PASSWORD\"),\n\
                  \x20       host=env[\"POSTGRES_HOST\"],\n\
                  \x20       port=int(env.get(\"POSTGRES_PORT\", \"5432\")),\n\
                  \x20       database=env[\"POSTGRES_DB\"],\n\
                  \x20       query={\"sslmode\": sslmode} if sslmode else {},\n\
                  \x20   )\n";
    assert_eq!(lines(&parse("app/db.py", source)), vec![9, 23, 26, 27, 28, 29, 30]);
    assert!(lines(&parse("app/config.py", source)).is_empty());
}

#[test]
fn python_annotation_parsing_and_union_guards() {
    let source = "import os\n\
                  import typing\n\
                  from collections.abc import Callable, Mapping, MutableMapping\n\
                  from typing import Annotated, Optional\n\
                  \n\
                  DB_KEY = \"DATABASE_URL\"\n\
                  \n\
                  \n\
                  def optional_variants(\n\
                  \x20   env: Annotated[Mapping[str, str], \"dep\"] | None = None,\n\
                  \x20   environ: None | Optional[dict[str, typing.Optional[str]]] = None,\n\
                  ) -> tuple[str, str | None]:\n\
                  \x20   return (env[\"DATABASE_URL\"] if env else \"\"), (environ.get(DB_KEY) if environ else None)\n\
                  \n\
                  \n\
                  def kw_pos_and_mutable(*, env: MutableMapping[str, str], environ) -> tuple[str, str]:\n\
                  \x20   return env[\"REDIS_URL\"], environ.get(\"QUEUE_URL\", \"\")\n\
                  \n\
                  \n\
                  def environ_type(mapping: os._Environ[str]) -> str:\n\
                  \x20   return mapping[\"SECRET_KEY\"]\n\
                  \n\
                  \n\
                  def non_env_unions(\n\
                  \x20   env: dict[str, int] | CustomEnv,\n\
                  \x20   environ: Callable[[os._Environ[str]], None],\n\
                  \x20   env_map: My_Environ,\n\
                  \x20   data: Mapping[str, str],\n\
                  ) -> object:\n\
                  \x20   return env[\"TOTAL_SCORE\"], environ[\"CALLBACK_KEY\"], env_map[\"CUSTOM_KEY\"], data[\"REGULAR_KEY\"]\n";
    assert_eq!(lines(&parse("app/annotations.py", source)), vec![13, 17, 21]);
}

#[test]
fn python_bypasses_splats_parens_closures_and_flow_order() {
    let source = "import os\n\
                  import os as operating_system\n\
                  from collections.abc import Mapping\n\
                  from types import MappingProxyType\n\
                  \n\
                  \n\
                  def wrapped_and_inline() -> tuple[object, ...]:\n\
                  \x20   a = os.environ.copy()[\"DATABASE_URL\"]\n\
                  \x20   b = dict(os.environ)[\"POSTGRES_DB\"]\n\
                  \x20   c = os.getenv(default=\"5432\", key=\"POSTGRES_PORT\")\n\
                  \x20   d = os.environ.pop(\"TEMP_TOKEN\", None)\n\
                  \x20   e = operating_system.environ[\"API_KEY\"]\n\
                  \x20   return a, b, c, d, e\n\
                  \n\
                  \n\
                  def alias_splat_and_parens(env: Mapping[str, str] | None = None) -> str:\n\
                  \x20   raw = os.environ\n\
                  \x20   splat = {**os.environ}\n\
                  \x20   resolved = (\n\
                  \x20       env or os.environ\n\
                  \x20   )\n\
                  \x20   if (walrus := os.environ):\n\
                  \x20       _ = walrus[\"WALRUS_KEY\"]\n\
                  \x20   return parse_db(raw) + parse_db({**os.environ}) + splat[\"SPLAT_KEY\"] + resolved[\"RESOLVED_KEY\"]\n\
                  \n\
                  \n\
                  def bare_annotation_and_closure(env: Mapping[str, str]) -> str:\n\
                  \x20   env: Mapping[str, str]\n\
                  \x20   def inner() -> str:\n\
                  \x20       local_env = env\n\
                  \x20       return local_env[\"CLOSURE_KEY\"]\n\
                  \x20   return env[\"BARE_ANN_KEY\"] + inner()\n\
                  \n\
                  \n\
                  def flow_order_and_non_subprocess(env: Mapping[str, str]) -> str:\n\
                  \x20   first = env[\"BEFORE_REASSIGN\"]\n\
                  \x20   env = {\"BEFORE_REASSIGN\": \"local\"}\n\
                  \x20   _ = run_app(os.environ)\n\
                  \x20   _ = process_config(MappingProxyType(os.environ))\n\
                  \x20   return first + env[\"BEFORE_REASSIGN\"]\n";
    assert_eq!(
        lines(&parse("app/bypasses.py", source)),
        vec![8, 9, 10, 11, 12, 23, 24, 31, 32, 36, 38, 39]
    );
}

#[test]
fn python_shadowing_wsgi_config_loader_and_subprocesses_are_clean() {
    let source = "import asyncio\n\
                  import os\n\
                  import subprocess\n\
                  from collections.abc import Mapping\n\
                  from os import environ\n\
                  \n\
                  from app.config import AppConfig\n\
                  from app.settings.db import load_db_settings\n\
                  \n\
                  \n\
                  def shadowed_import_param(environ: dict[str, int]) -> int:\n\
                  \x20   return environ[\"TOTAL_SCORE\"]\n\
                  \n\
                  \n\
                  def shadowed_import_local() -> str:\n\
                  \x20   environ = {\"API_KEY\": \"local\"}\n\
                  \x20   return environ[\"API_KEY\"]\n\
                  \n\
                  \n\
                  def lambda_and_loop_shadows(env: Mapping[str, str], items: list[dict[str, str]]) -> list[str]:\n\
                  \x20   mapped = list(map(lambda env: env[\"ITEM_CODE\"], items))\n\
                  \x20   comp = [env[\"ITEM_CODE\"] for env in items]\n\
                  \x20   out: list[str] = []\n\
                  \x20   for env in items:\n\
                  \x20       out.append(env[\"ITEM_CODE\"])\n\
                  \x20   return mapped + comp + out\n\
                  \n\
                  \n\
                  def application(environ, start_response):\n\
                  \x20   return [environ[\"REQUEST_METHOD\"], environ.get(\"PATH_INFO\"), environ.get(\"HTTP_HOST\")]\n\
                  \n\
                  \n\
                  def config_loader_and_subprocesses(cmd: list[str]) -> None:\n\
                  \x20   _ = AppConfig.from_env(os.environ)\n\
                  \x20   _ = load_db_settings(os.environ)\n\
                  \x20   env = os.environ.copy()\n\
                  \x20   env[\"CUSTOM_FLAG\"] = \"1\"\n\
                  \x20   del env[\"OLD_FLAG\"]\n\
                  \x20   _ = (env.get(\"PATH\"), env.get(\"WAYLAND_DISPLAY\"), env.get(\"TZ\"))\n\
                  \x20   subprocess.run(cmd, env=env, check=True, timeout=5)\n\
                  \x20   subprocess.Popen(cmd, env=os.environ)\n\
                  \x20   os.execvpe(\"python\", cmd, os.environ)\n\
                  \x20   run_command(cmd, env=os.environ)\n";
    assert!(lines(&parse("app/clean.py", source)).is_empty());
}

#[test]
fn script_lexical_scopes_aliases_spreads_and_forwarding() {
    let source = "const MODULE_ENV = process.env;\n\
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
    assert_eq!(
        lines(&parse_script("app/aliases.ts", source)),
        vec![4, 15, 23, 32, 37, 38, 39, 40, 41, 42, 43]
    );
}

#[test]
fn script_esm_imports_readonly_types_map_get_and_destructured_params() {
    let source = "import process from \"node:process\";\n\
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
    assert_eq!(
        lines(&parse_script("app/types.ts", source)),
        vec![7, 8, 9, 10, 11, 19, 20, 23, 24, 25]
    );
}

#[test]
fn script_false_positive_traps_stay_clean() {
    let source = "import { spawn } from \"node:child_process\";\n\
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
    assert!(lines(&parse_script("app/clean.ts", source)).is_empty());
}

#[test]
fn script_config_path_boundaries() {
    let source = "export function load() { return process.env.API_KEY; }\n";
    for path in [
        "apps/web/vite.config.ts",
        "drizzle.config.ts",
        "eslint.config.mjs",
        "src/config/db.ts",
        "src/settings/auth.ts",
    ] {
        assert!(lines(&parse_script(path, source)).is_empty(), "{path}");
    }
    for path in ["src/services/billing.config.ts", "src/config-loader.ts", "main.ts"] {
        assert_eq!(lines(&parse_script(path, source)), vec![1], "{path}");
    }
}

#[test]
fn settings_reads_exempt_public_and_process_values() {
    let source = "const atStartup = process.env.API_URL;\n\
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
    assert_eq!(lines(&parse_script("application.ts", source)), vec![1, 3, 8, 11]);
}

#[test]
fn imported_process_is_not_the_node_global() {
    let source = "import process from './fake';\nfunction load() { return process.env.TOKEN; }";
    assert!(lines(&parse_script("application.ts", source)).is_empty());
}

#[test]
fn process_bindings_do_not_leak_between_siblings() {
    let source = "function sibling() { const process = fake; return process; }\n\
                  function load() { return process.env.TOKEN; }\n\
                  function destructured(input) { const {process} = input; return process.env.TOKEN; }\n\
                  function renamed({process: unrelated}) { return process.env.TOKEN; }\n\
                  function scopes(input) {\n\
                  \x20 for (const process of input) { consume(process.env.TOKEN); }\n\
                  \x20 try {} catch ({other: process}) { consume(process.env.TOKEN); }\n\
                  \x20 return process.env.TOKEN;\n\
                  }\n";
    assert_eq!(lines(&parse_script("application.ts", source)), vec![2, 4, 8]);
}
