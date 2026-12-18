mod subprocess;

use crate::checks::boundaries::data_flow::common::regex_matches;
use crate::syntax::ParsedFile;
use regex::Regex;
use std::sync::LazyLock;
pub use subprocess::{
    PY_SUBPROCESS_PREFIXES, SCRIPT_RUNTIME_SUBPROCESSES, SCRIPT_SUBPROCESS_MODULES, is_command_runner_callee,
    is_subprocess_callee,
};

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
pub const RUST_PROCESS_VARIABLES: &[&str] = &["COLORTERM", "RUST_LOG", "RUST_BACKTRACE"];
static PROCESS_VARIABLES: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:",
        r"PATH|Path|PATHEXT|HOME|HOMEDRIVE|HOMEPATH|USER(?:NAME|PROFILE)?|SHELL|TERM|EDITOR|VISUAL|PAGER|TE?MP(?:DIR)?|PWD",
        r"|LANG|LC_\w+|TZ|XDG_\w+|(?:WAYLAND_)?DISPLAY|COLUMNS|LINES|NO_COLOR|FORCE_COLOR|CI|VIRTUAL_ENV|PYTHON\w*|SSH_\w+",
        r"|NODE_OPTIONS",
        r"|(?:LOCAL)?APPDATA|SYSTEMROOT|SystemRoot|SYSTEMDRIVE|SystemDrive|COMSPEC|ComSpec|HOSTNAME|COMPUTERNAME",
        r"|KUBERNETES_\w+|PROGRAMFILES(?:\(X86\)|W6432)?|ProgramFiles|PROGRAMDATA|ProgramData|ALLUSERSPROFILE|WINDIR",
        r"|SSL_CERT_(?:FILE|DIR)|(?:HTTPS?|NO|ALL)_PROXY|(?:https?|no|all)_proxy",
        r"|BUILDKITE(?:_\w+)?|GITHUB_(?:ACTIONS|REF|REF_NAME|REPOSITORY|SERVER_URL|SHA|WORKFLOW|RUN_\w+|WORKSPACE|EVENT_\w+|OUTPUT|STEP_SUMMARY)",
        r")$"
    ))
    .ok()
});
static WSGI_VARIABLES: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:",
        r"REQUEST_METHOD|PATH_INFO|QUERY_STRING|SCRIPT_NAME|SERVER_NAME|SERVER_PORT|SERVER_PROTOCOL|SERVER_SOFTWARE",
        r"|CONTENT_TYPE|CONTENT_LENGTH|RAW_URI|REQUEST_URI|REMOTE_ADDR|REMOTE_PORT|REMOTE_USER|AUTH_TYPE|HTTPS",
        r"|GATEWAY_INTERFACE|HTTP_\w+|WSGI_\w+",
        r")$"
    ))
    .ok()
});

pub fn is_app_setting(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte == b'_' || byte.is_ascii_alphabetic())
        && bytes.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
        && !regex_matches(&PROCESS_VARIABLES, name)
}

pub fn is_rust_app_setting(name: &str) -> bool {
    is_app_setting(name) && !RUST_PROCESS_VARIABLES.contains(&name) && !name.starts_with("CARGO_")
}

pub fn is_upper_app_setting(name: &str, allow_wsgi: bool) -> bool {
    let mut bytes = name.bytes();
    let first = bytes.next();
    let second = bytes.next();
    first.is_some_and(|byte| byte.is_ascii_uppercase())
        && second.is_some_and(|byte| byte == b'_' || byte.is_ascii_uppercase() || byte.is_ascii_digit())
        && bytes.all(|byte| byte == b'_' || byte.is_ascii_uppercase() || byte.is_ascii_digit())
        && !regex_matches(&PROCESS_VARIABLES, name)
        && !(allow_wsgi && regex_matches(&WSGI_VARIABLES, name))
}

pub fn is_settings_file(parsed: &ParsedFile, allow_tool_configs: bool) -> bool {
    let path = parsed.pure_path();
    let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
    let in_settings_dir = path.parent().is_some_and(|parent| {
        parent
            .components()
            .any(|part| SETTINGS_FILE_STEMS.contains(&part.as_os_str().to_string_lossy().as_ref()))
    });
    in_settings_dir
        || SETTINGS_FILE_STEMS.contains(&stem)
        || (allow_tool_configs
            && stem.ends_with(".config")
            && TOOL_CONFIG_PREFIXES.contains(&stem.trim_end_matches(".config")))
}

pub fn is_script_app_setting(key: &str, upper_only: bool) -> bool {
    let matches = if upper_only {
        is_upper_app_setting(key, false)
    } else {
        is_app_setting(key)
    };
    matches && !PUBLIC_PREFIXES.iter().any(|prefix| key.starts_with(prefix)) && !SCRIPT_EXEMPT_KEYS.contains(&key)
}

fn strip_module_extension(part: &str) -> &str {
    MODULE_EXTENSIONS
        .iter()
        .find_map(|extension| part.strip_suffix(extension))
        .unwrap_or(part)
}

pub fn is_settings_module_target(qualified: Option<&str>, separator: char, include_leaf: bool) -> bool {
    let Some(qualified) = qualified.filter(|qualified| qualified.contains("config") || qualified.contains("settings"))
    else {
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
