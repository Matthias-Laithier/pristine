//! SAFE-1 shared rules: settings-file classification and subprocess/settings
//! callee recognition.

use std::sync::LazyLock;

use regex::Regex;

use crate::syntax::ParsedFile;

pub const CHECK_ID: &str = "SAFE-1";
pub const MESSAGE: &str = "environment read outside a config/settings module; define a typed settings class in config or settings and pass it in";
pub const SETTINGS_FILE_STEMS: &[&str] = &["config", "settings"];
pub const MODULE_EXTENSIONS: &[&str] = &[".py", ".ts", ".tsx", ".js", ".jsx", ".mts", ".cts", ".mjs", ".cjs"];
pub const TOOL_CONFIG_PREFIXES: &[&str] = &[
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
];
pub const PY_ENV_PARAM_NAMES: &[&str] = &["env", "environ", "environment", "env_vars", "env_map"];
pub const SCRIPT_ENV_PARAM_NAMES: &[&str] = &["env", "environ", "environment", "envVars", "envMap"];
pub const PUBLIC_PREFIXES: &[&str] = &["NEXT_PUBLIC_", "REACT_APP_", "VITE_", "PUBLIC_"];
pub const SCRIPT_EXEMPT_KEYS: &[&str] = &["NODE_ENV", "NODE_OPTIONS", "NEXT_RUNTIME"];
pub const PY_SUBPROCESS_PREFIXES: &[&str] = &[
    "subprocess.",
    "asyncio.create_subprocess_",
    "anyio.open_process",
    "os.exec",
    "os.spawn",
    "os.posix_spawn",
    "pty.",
];
pub const SCRIPT_SUBPROCESS_MODULES: &[&str] = &[
    "child_process",
    "node:child_process",
    "worker_threads",
    "node:worker_threads",
    "execa",
    "cross-spawn",
];
pub const SCRIPT_RUNTIME_SUBPROCESSES: &[&str] = &["Deno.Command", "electron.launch"];
pub const COMMAND_RUNNER_TAILS: &[&str] = &["run", "run_checked", "run_inherited", "sh", "execute"];

static VARIABLE_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*$").expect("valid variable name regex"));
static UPPER_SETTING_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Z][A-Z0-9_]+$").expect("valid upper setting regex"));
static PROCESS_VARIABLES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        concat!(
            r"^(?:",
            r"PATH|Path|PATHEXT|HOME|HOMEDRIVE|HOMEPATH|USER(?:NAME|PROFILE)?|SHELL|TERM|EDITOR|VISUAL|PAGER|TE?MP(?:DIR)?|PWD",
            r"|LANG|LC_\w+|TZ|XDG_\w+|(?:WAYLAND_)?DISPLAY|COLUMNS|LINES|NO_COLOR|FORCE_COLOR|CI|VIRTUAL_ENV|PYTHON\w*|SSH_\w+",
            r"|NODE_OPTIONS",
            r"|(?:LOCAL)?APPDATA|SYSTEMROOT|SystemRoot|SYSTEMDRIVE|SystemDrive|COMSPEC|ComSpec|HOSTNAME|COMPUTERNAME",
            r"|KUBERNETES_\w+|PROGRAMFILES(?:\(X86\)|W6432)?|ProgramFiles|PROGRAMDATA|ProgramData|ALLUSERSPROFILE|WINDIR",
            r"|SSL_CERT_(?:FILE|DIR)|(?:HTTPS?|NO|ALL)_PROXY|(?:https?|no|all)_proxy",
            r"|BUILDKITE(?:_\w+)?|GITHUB_(?:ACTIONS|REF|REF_NAME|REPOSITORY|SERVER_URL|SHA|WORKFLOW|RUN_\w+|WORKSPACE|EVENT_\w+|OUTPUT|STEP_SUMMARY)",
            r")$"
        ),
    )
    .expect("valid process variables regex")
});
static WSGI_VARIABLES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:",
        r"REQUEST_METHOD|PATH_INFO|QUERY_STRING|SCRIPT_NAME|SERVER_NAME|SERVER_PORT|SERVER_PROTOCOL|SERVER_SOFTWARE",
        r"|CONTENT_TYPE|CONTENT_LENGTH|RAW_URI|REQUEST_URI|REMOTE_ADDR|REMOTE_PORT|REMOTE_USER|AUTH_TYPE|HTTPS",
        r"|GATEWAY_INTERFACE|HTTP_\w+|WSGI_\w+",
        r")$"
    ))
    .expect("valid wsgi variables regex")
});
static CAMEL_SPLIT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([a-z0-9])([A-Z])").expect("valid camel split regex"));
static SUBPROCESS_NAME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:^|_)(?:popen|spawn\w*|execve\w*|exec_file\w*|exec_sync|exec_async|exec_cmd|exec_command|exec_shell|exec_tool|execa|fork|subprocess|stdio_server_parameters|run_cmd|run_command|run_subprocess|run_process|run_shell|run_tool)(?:_|$)",
    )
    .expect("valid subprocess name regex")
});

pub fn is_app_setting(name: &str) -> bool {
    VARIABLE_NAME.is_match(name) && !PROCESS_VARIABLES.is_match(name)
}

pub fn is_upper_app_setting(name: &str, allow_wsgi: bool) -> bool {
    if !UPPER_SETTING_NAME.is_match(name) || PROCESS_VARIABLES.is_match(name) {
        return false;
    }
    !(allow_wsgi && WSGI_VARIABLES.is_match(name))
}

pub fn is_settings_file(parsed: &ParsedFile, allow_tool_configs: bool) -> bool {
    let path = parsed.pure_path();
    let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or("");
    let in_settings_dir = path
        .parent()
        .map(|parent| {
            parent
                .components()
                .any(|part| SETTINGS_FILE_STEMS.contains(&part.as_os_str().to_string_lossy().as_ref()))
        })
        .unwrap_or(false);
    if in_settings_dir || SETTINGS_FILE_STEMS.contains(&stem) {
        return true;
    }
    if !allow_tool_configs || !stem.ends_with(".config") {
        return false;
    }
    TOOL_CONFIG_PREFIXES.contains(&stem.trim_end_matches(".config"))
}

pub fn is_script_app_setting(key: &str, upper_only: bool) -> bool {
    let matches = if upper_only {
        is_upper_app_setting(key, false)
    } else {
        is_app_setting(key)
    };
    matches && !PUBLIC_PREFIXES.iter().any(|prefix| key.starts_with(prefix)) && !SCRIPT_EXEMPT_KEYS.contains(&key)
}

fn snake_case(tail: &str) -> String {
    CAMEL_SPLIT_RE.replace_all(tail, "${1}_${2}").to_lowercase()
}

pub fn is_subprocess_callee(callee: &str, qualified: Option<&str>) -> bool {
    if SCRIPT_RUNTIME_SUBPROCESSES.contains(&callee) {
        return true;
    }
    if let Some(qualified) = qualified {
        if PY_SUBPROCESS_PREFIXES
            .iter()
            .any(|prefix| qualified.starts_with(prefix))
        {
            return true;
        }
        if SCRIPT_SUBPROCESS_MODULES.contains(&qualified.split('/').next().unwrap_or("")) {
            return true;
        }
    }
    let snake = snake_case(callee.rsplit('.').next().unwrap_or(""));
    matches!(snake.as_str(), "exec" | "execfile" | "execsync" | "execfilesync") || SUBPROCESS_NAME_RE.is_match(&snake)
}

pub fn is_command_runner_callee(callee: &str) -> bool {
    let tail = callee.rsplit('.').next().unwrap_or("").trim_start_matches('_');
    let snake = snake_case(tail);
    COMMAND_RUNNER_TAILS.contains(&snake.as_str())
}

fn strip_module_extension(part: &str) -> &str {
    MODULE_EXTENSIONS
        .iter()
        .find_map(|extension| part.strip_suffix(extension))
        .unwrap_or(part)
}

pub fn is_settings_module_target(qualified: Option<&str>, separator: char, include_leaf: bool) -> bool {
    let Some(qualified) = qualified else {
        return false;
    };
    let normalized = qualified.replace('\\', &separator.to_string());
    let parts: Vec<&str> = normalized
        .split(separator)
        .filter(|part| !part.is_empty())
        .map(strip_module_extension)
        .collect();
    let scope_parts = if include_leaf {
        &parts[..]
    } else {
        parts.split_last().map_or(&[][..], |(_, rest)| rest)
    };
    scope_parts.iter().any(|part| SETTINGS_FILE_STEMS.contains(part))
}
