import re

from pristine.syntax.parsing import ParsedFile

CHECK_ID = "SAFE-1"
MESSAGE = "environment read outside a config/settings module; define a typed settings class in config or settings and pass it in"
SETTINGS_FILE_STEMS = frozenset({"config", "settings"})
MODULE_EXTENSIONS = (".py", ".ts", ".tsx", ".js", ".jsx", ".mts", ".cts", ".mjs", ".cjs")
TOOL_CONFIG_PREFIXES = frozenset(
    {
        "astro",
        "babel",
        "capacitor",
        "craco",
        "cypress",
        "docusaurus",
        "drizzle",
        "electron",
        "electron-builder",
        "electron.vite",
        "esbuild",
        "eslint",
        "expo",
        "gatsby",
        "jest",
        "knip",
        "metro",
        "next",
        "nuxt",
        "playwright",
        "postcss",
        "prettier",
        "prisma",
        "remix",
        "rollup",
        "rsbuild",
        "rspack",
        "storybook",
        "svelte",
        "tailwind",
        "tsup",
        "uno",
        "vite",
        "vitest",
        "webpack",
        "windi",
    }
)
PY_ENV_PARAM_NAMES = frozenset({"env", "environ", "environment", "env_vars", "env_map"})
SCRIPT_ENV_PARAM_NAMES = frozenset({"env", "environ", "environment", "envVars", "envMap"})
PUBLIC_PREFIXES = ("NEXT_PUBLIC_", "REACT_APP_", "VITE_", "PUBLIC_")
SCRIPT_EXEMPT_KEYS = frozenset({"NODE_ENV", "NODE_OPTIONS", "NEXT_RUNTIME"})
VARIABLE_NAME = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
UPPER_SETTING_NAME = re.compile(r"[A-Z][A-Z0-9_]+")
PROCESS_VARIABLES = re.compile(
    r"PATH|Path|PATHEXT|HOME|HOMEDRIVE|HOMEPATH|USER(NAME|PROFILE)?|SHELL|TERM|EDITOR|VISUAL|PAGER|TE?MP(DIR)?|PWD"
    r"|LANG|LC_\w+|TZ|XDG_\w+|(WAYLAND_)?DISPLAY|COLUMNS|LINES|NO_COLOR|FORCE_COLOR|CI|VIRTUAL_ENV|PYTHON\w*|SSH_\w+"
    r"|NODE_OPTIONS"
    r"|(LOCAL)?APPDATA|SYSTEMROOT|SystemRoot|SYSTEMDRIVE|SystemDrive|COMSPEC|ComSpec|HOSTNAME|COMPUTERNAME"
    r"|KUBERNETES_\w+|PROGRAMFILES(\(X86\)|W6432)?|ProgramFiles|PROGRAMDATA|ProgramData|ALLUSERSPROFILE|WINDIR"
    r"|SSL_CERT_(FILE|DIR)|(HTTPS?|NO|ALL)_PROXY|(https?|no|all)_proxy"
    r"|BUILDKITE(_\w+)?|GITHUB_(ACTIONS|REF|REF_NAME|REPOSITORY|SERVER_URL|SHA|WORKFLOW|RUN_\w+|WORKSPACE|EVENT_\w+|OUTPUT|STEP_SUMMARY)"
)
WSGI_VARIABLES = re.compile(
    r"REQUEST_METHOD|PATH_INFO|QUERY_STRING|SCRIPT_NAME|SERVER_NAME|SERVER_PORT|SERVER_PROTOCOL|SERVER_SOFTWARE"
    r"|CONTENT_TYPE|CONTENT_LENGTH|RAW_URI|REQUEST_URI|REMOTE_ADDR|REMOTE_PORT|REMOTE_USER|AUTH_TYPE|HTTPS"
    r"|GATEWAY_INTERFACE|HTTP_\w+|WSGI_\w+"
)
PY_SUBPROCESS_PREFIXES = (
    "subprocess.",
    "asyncio.create_subprocess_",
    "anyio.open_process",
    "os.exec",
    "os.spawn",
    "os.posix_spawn",
    "pty.",
)
SCRIPT_SUBPROCESS_MODULES = frozenset(
    {"child_process", "node:child_process", "worker_threads", "node:worker_threads", "execa", "cross-spawn"}
)
SCRIPT_RUNTIME_SUBPROCESSES = frozenset({"Deno.Command", "electron.launch"})
CAMEL_SPLIT_RE = re.compile(r"([a-z0-9])([A-Z])")
SUBPROCESS_NAME_RE = re.compile(
    r"(^|_)(popen|spawn\w*|execve\w*|exec_file\w*|exec_sync|exec_async|exec_cmd|exec_command|exec_shell|exec_tool|execa"
    r"|fork|subprocess|stdio_server_parameters|run_cmd|run_command|run_subprocess|run_process|run_shell|run_tool)(_|$)"
)
COMMAND_RUNNER_TAILS = frozenset({"run", "run_checked", "run_inherited", "sh", "execute"})


def is_app_setting(name: str) -> bool:
    return VARIABLE_NAME.fullmatch(name) is not None and PROCESS_VARIABLES.fullmatch(name) is None


def is_upper_app_setting(name: str, *, allow_wsgi: bool = False) -> bool:
    if UPPER_SETTING_NAME.fullmatch(name) is None or PROCESS_VARIABLES.fullmatch(name) is not None:
        return False
    return not (allow_wsgi and WSGI_VARIABLES.fullmatch(name) is not None)


def is_settings_file(parsed: ParsedFile, *, allow_tool_configs: bool = False) -> bool:
    stem = parsed.pure_path.stem
    in_settings_dir = any(part in SETTINGS_FILE_STEMS for part in parsed.pure_path.parent.parts)
    if in_settings_dir or stem in SETTINGS_FILE_STEMS:
        return True
    if not allow_tool_configs or not stem.endswith(".config"):
        return False
    return stem.removesuffix(".config") in TOOL_CONFIG_PREFIXES


def is_script_app_setting(key: str, *, upper_only: bool = False) -> bool:
    matches = is_upper_app_setting(key) if upper_only else is_app_setting(key)
    return matches and not key.startswith(PUBLIC_PREFIXES) and key not in SCRIPT_EXEMPT_KEYS


def is_subprocess_callee(callee: str, qualified: str | None) -> bool:
    if callee in SCRIPT_RUNTIME_SUBPROCESSES:
        return True
    if qualified is not None:
        if qualified.startswith(PY_SUBPROCESS_PREFIXES):
            return True
        if qualified.split("/", 1)[0] in SCRIPT_SUBPROCESS_MODULES:
            return True
    tail = callee.rsplit(".", 1)[-1]
    snake = CAMEL_SPLIT_RE.sub(r"\1_\2", tail).lower()
    return snake in {"exec", "execfile", "execsync", "execfilesync"} or SUBPROCESS_NAME_RE.search(snake) is not None


def is_command_runner_callee(callee: str) -> bool:
    tail = callee.rsplit(".", 1)[-1].lstrip("_")
    snake = CAMEL_SPLIT_RE.sub(r"\1_\2", tail).lower()
    return snake in COMMAND_RUNNER_TAILS


def _strip_module_extension(part: str) -> str:
    for ext in MODULE_EXTENSIONS:
        if part.endswith(ext):
            return part.removesuffix(ext)
    return part


def is_settings_module_target(qualified: str | None, *, separator: str, include_leaf: bool = False) -> bool:
    if qualified is None:
        return False
    parts = [_strip_module_extension(p) for p in qualified.replace("\\", separator).split(separator) if p]
    scope_parts = parts if include_leaf else parts[:-1]
    return any(part in SETTINGS_FILE_STEMS for part in scope_parts)
