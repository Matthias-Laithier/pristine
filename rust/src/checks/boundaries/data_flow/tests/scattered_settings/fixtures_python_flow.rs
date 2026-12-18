pub(super) const HOSTED_URL: &str = "from collections.abc import Mapping\n\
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

pub(super) const ANNOTATIONS: &str = "import os\n\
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

pub(super) const BYPASSES: &str = "import os\n\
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

pub(super) const CLEAN_PY: &str = "import asyncio\n\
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
